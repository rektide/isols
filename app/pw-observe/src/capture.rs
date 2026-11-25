use super::{Args, devices, report::Report, watch::Watch};
use pipewire_native::{
    context::Context,
    core::{Core, CoreEvents},
    main_loop::MainLoop,
    properties::Properties,
    proxy::{
        HasProxy, ProxyEvents,
        profiler::{Profiler, ProfilerEvents},
        registry::RegistryEvents,
    },
    types,
};
use std::{
    error::Error,
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

struct Entered(MainLoop);
impl Drop for Entered {
    fn drop(&mut self) {
        self.0.leave();
    }
}

type Errors = Arc<Mutex<Option<io::Error>>>;

fn step(ml: &MainLoop, errors: &Errors, deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    ml.iterate(Some(remaining.min(Duration::from_millis(100))))?;
    errors.lock().unwrap().take().map_or(Ok(()), Err)
}

fn round_trip(ml: &MainLoop, core: &Core, errors: &Errors, done: &Mutex<Option<u32>>) -> io::Result<()> {
    let seq = core.sync()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while *done.lock().unwrap() != Some(seq) {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "PipeWire round trip timed out"));
        }
        step(ml, errors, deadline)?;
    }
    Ok(())
}

pub(super) fn run(args: Args) -> Result<(), Box<dyn Error>> {
    pipewire_native::init();
    let ml = MainLoop::new(&Properties::new()).ok_or("could not initialize the SPA main loop")?;
    ml.enter();
    let _entered = Entered(ml.clone());
    let context = Context::new(&ml, Properties::new())?;
    let core = context.connect(None)?;
    let registry = core.registry()?;
    let error = Errors::default();
    let core_error = error.clone();
    let done = Arc::new(Mutex::new(None));
    let received = done.clone();
    let device_snapshot = args.devices;
    core.add_listener(CoreEvents::new(
        None,
        Some(Box::new(move |id, seq| {
            if id == 0 {
                *received.lock().unwrap() = Some(seq);
            }
        })),
        Some(Box::new(move |id, _, code, msg| {
            // A snapshot can still report the other devices if one query fails.
            if !device_snapshot || id == 0 {
                *core_error.lock().unwrap() = Some(io::Error::other(format!("PipeWire object {id}: {msg} ({code})")));
            }
        })),
    ));
    let transport_error = error.clone();
    core.proxy().add_listener(ProxyEvents {
        error: Some(Box::new(move |_, code, msg| {
            *transport_error.lock().unwrap() = Some(io::Error::other(format!("PipeWire transport: {msg} ({code})")));
        })),
        ..Default::default()
    });
    let sync = || round_trip(&ml, &core, &error, &done);
    if args.devices {
        devices::snapshot(&registry, args.node, sync, io::BufWriter::new(io::stdout()))?;
        return Ok(());
    }

    let advertised = Arc::new(Mutex::new(None));
    let found = advertised.clone();
    registry.add_listener(RegistryEvents {
        global: Some(Box::new(move |id, _, ty, version, _| {
            if ty == types::interface::PROFILER {
                *found.lock().unwrap() = Some((id, version));
            }
        })),
        ..Default::default()
    });
    // The registry round trip distinguishes a missing profiler from an idle graph.
    sync()?;
    let (id, version) = advertised
        .lock()
        .unwrap()
        .take()
        .ok_or("no Profiler interface advertised (check libpipewire-module-profiler and permissions)")?;
    let proxy = registry
        .bind(id, types::interface::PROFILER, version.min(3))?
        .downcast::<Profiler>()
        .ok_or("unexpected Profiler proxy type")?;
    let removed = error.clone();
    proxy.proxy().add_listener(ProxyEvents {
        removed: Some(Box::new(move || {
            *removed.lock().unwrap() = Some(io::Error::other("Profiler object was removed"));
        })),
        ..Default::default()
    });
    let report = Arc::new(Mutex::new(if args.watch {
        Output::Watch(Watch::new(io::BufWriter::new(io::stdout()), args.node.clone())?)
    } else {
        Output::Capture(Report::new(args.format, io::BufWriter::new(io::stdout()))?)
    }));
    let (writer, write_error, filter) = (report.clone(), error.clone(), args.node.clone());
    let hook = proxy.add_listener(ProfilerEvents {
        profile: Some(Box::new(move |sample| {
            // This runs on our observer's control thread, not the module's data loop.
            let _span = tracing::info_span!("observer.profile_sample").entered();
            let mut err = write_error.lock().unwrap();
            if err.is_none() {
                *err = writer.lock().unwrap().sample(sample, &filter).err();
            }
        })),
    });
    let deadline = args
        .seconds
        .map(|s| Instant::now() + Duration::from_secs(s.get().into()))
        .or_else(|| (!args.watch).then(|| Instant::now() + Duration::from_secs(5)));
    let mut result = Ok(());
    while deadline.is_none_or(|d| Instant::now() < d) {
        result = step(&ml, &error, deadline.unwrap_or_else(|| Instant::now() + Duration::from_millis(100))).and_then(|()| report.lock().unwrap().tick());
        if result.is_err() {
            break;
        }
    }
    proxy.remove_listener(hook);
    let mut report = report.lock().unwrap();
    report.finish()?;
    result?;
    if let Output::Capture(report) = &*report {
        eprintln!("{} graph samples; {} matching node observations", report.samples, report.matches);
        if report.matches == 0 {
            return Err(format!("no active node matched {:?} during capture; check pw-top or try --node ''", args.node).into());
        }
    }
    Ok(())
}

enum Output {
    Capture(Report<io::BufWriter<io::Stdout>>),
    Watch(Watch<io::BufWriter<io::Stdout>>),
}

impl Output {
    fn sample(&mut self, s: &pipewire_native::proxy::profiler::ProfilerSample<'_>, filter: &str) -> io::Result<()> {
        match self {
            Self::Capture(r) => r.sample(s, filter),
            Self::Watch(w) => w.sample(s),
        }
    }
    fn tick(&mut self) -> io::Result<()> {
        match self {
            Self::Capture(_) => Ok(()),
            Self::Watch(w) => w.tick(),
        }
    }
    fn finish(&mut self) -> io::Result<()> {
        match self {
            Self::Capture(r) => r.finish(),
            Self::Watch(w) => w.finish(),
        }
    }
}
