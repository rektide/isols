use super::{Args, report::Report};
use pipewire_native::{
    context::Context,
    core::CoreEvents,
    main_loop::MainLoop,
    properties::Properties,
    proxy::{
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

pub(super) fn run(args: Args) -> Result<(), Box<dyn Error>> {
    pipewire_native::init();
    let ml = MainLoop::new(&Properties::new()).ok_or("could not initialize the SPA main loop")?;
    ml.enter();
    let _entered = Entered(ml.clone());
    let context = Context::new(&ml, Properties::new())?;
    let core = context.connect(None)?;
    let registry = core.registry()?;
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
    let error = Arc::new(Mutex::new(None::<io::Error>));
    let core_error = error.clone();
    core.add_listener(CoreEvents::new(
        None,
        None,
        Some(Box::new(move |id, _, code, msg| {
            *core_error.lock().unwrap() = Some(io::Error::other(format!("PipeWire object {id}: {msg} ({code})")));
        })),
    ));
    let report = Arc::new(Mutex::new(Report::new(args.format, io::BufWriter::new(io::stdout()))?));
    let mut bound = None;
    let deadline = Instant::now() + Duration::from_secs(args.seconds.get().into());
    let mut result = Ok(());
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        result = ml.iterate(Some(remaining.min(Duration::from_millis(100)))).map(|_| ());
        if let Some(err) = error.lock().unwrap().take() {
            result = Err(err);
        }
        if result.is_err() {
            break;
        }
        if bound.is_none()
            && let Some((id, version)) = advertised.lock().unwrap().take()
        {
            let proxy = registry
                .bind(id, types::interface::PROFILER, version.min(3))?
                .downcast::<Profiler>()
                .ok_or("unexpected Profiler proxy type")?;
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
            bound = Some((proxy, hook));
        }
    }
    let has_profiler = bound.is_some();
    if let Some((proxy, hook)) = bound {
        proxy.remove_listener(hook);
    }
    let mut report = report.lock().unwrap();
    report.finish()?;
    result?;
    if !has_profiler {
        return Err("no Profiler interface advertised (check libpipewire-module-profiler and permissions)".into());
    }
    eprintln!("{} graph samples; {} matching node observations", report.samples, report.matches);
    if report.matches == 0 {
        return Err(format!("no active node matched {:?} during capture; check pw-top or try --node ''", args.node).into());
    }
    Ok(())
}
