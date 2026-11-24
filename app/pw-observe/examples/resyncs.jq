# PipeWire 1.6.9 alsa_write_sync logs delay and target in frames. Restrict to
# the playback message (capture's message has no avail). Keep the suppressed
# number separate: its limiter is shared, so these are not all known resyncs.
reduce (inputs | capture("spa\\.alsa: (?<pcm>\\S+): follower avail:[0-9]+ delay:(?<delay>-?[0-9]+) target:(?<target>-?[0-9]+) thr:[0-9]+, resync \\((?<suppressed>[0-9]+) suppressed\\)")) as $r
  ({}; (($r.delay|tonumber) - ($r.target|tonumber)) as $delta |
    .[$r.pcm] |= (. // {visible:0, rewind_path:0, silence_path:0, max_abs_error_frames:0, reported_suppressed:0} |
      .visible += 1 | .rewind_path += (if $delta > 0 then 1 else 0 end) |
      .silence_path += (if $delta < 0 then 1 else 0 end) |
      .max_abs_error_frames = ([.max_abs_error_frames, (if $delta < 0 then -$delta else $delta end)] | max) |
      .reported_suppressed += ($r.suppressed|tonumber)))
