# Summarize a short JSONL capture; associate nodes with visible outgoing links
# in a contemporaneous pw-dump snapshot. IDs are local to a graph lifetime.
def median_us:
  map(select(type == "number")) | sort | length as $n |
  if $n == 0 then null else (.[(($n - 1) / 2 | floor)] + .[($n / 2 | floor)]) / 2000 end;

$dump[0] as $graph |
INDEX($graph[] | select(.type == "PipeWire:Interface:Node"); .id) as $nodes |
[$graph[] | select(.type == "PipeWire:Interface:Link" and .info.state == "active") | .info] as $links |
group_by([.driver_id, .node_id, .node_name])[] |
.[0] as $r |
{ node: $r.node_name, driver: $r.driver_name, observations: length,
  median_wait_us: (map(.wait_ns) | median_us), median_process_us: (map(.busy_ns) | median_us),
  active_downstream_at_snapshot:
    (if $nodes[$r.node_id | tostring].info.props["node.name"] != $r.node_name then null
     else [$links[] | select(.["output-node-id"] == $r.node_id) |
           $nodes[.["input-node-id"] | tostring].info.props["node.name"]] | unique end) }
