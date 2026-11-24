# Fields match PipeWire 1.6.9 alsa_write_sync. alsa_read_sync (capture)
# omits avail and uses different correction semantics.
def playback_resync:
  capture("spa\\.alsa: (?<pcm>\\S+): follower avail:[0-9]+ delay:(?<delay>-?[0-9]+) target:(?<target>-?[0-9]+) thr:[0-9]+, resync \\((?<suppressed>[0-9]+) suppressed\\)") |
  {pcm, error_frames: ((.delay|tonumber) - (.target|tonumber)), suppressed: (.suppressed|tonumber)};
