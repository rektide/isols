include "playback-resync";

# Streaming, one boot, 20 ms sliding window on journal receipt time. Flag
# each playback warning for which another distinct PCM is also in the window.
# Keep only the most recent message per device. One burst can extend across
# several output records; don't count records as disjoint glitches.
foreach (inputs | . as $entry | .MESSAGE | strings | playback_resync |
  . + {at_us: ($entry.__MONOTONIC_TIMESTAMP|tonumber), unix_ms: (($entry.__REALTIME_TIMESTAMP|tonumber) / 1000 | floor)}) as $r
  ({};
   with_entries(select(.value.at_us >= $r.at_us - 20000 and .value.at_us <= $r.at_us)) | .[$r.pcm] = $r;
   select(length > 1) | [.[]] | sort_by(.at_us) |
   {unix_ms: .[-1].unix_ms, span_ms: ((.[-1].at_us - .[0].at_us) / 1000), devices: map({pcm, error_frames})})
