# One chart block of every mark, and one that is not drawn: `names` and `specs`, side by side.
# Sourced by reply-charts.sh (Mac) and ios-chart.sh (iPhone).
rows='{"values":[{"d":"2026-01-01","day":"Mon","n":3,"s":"green"},{"d":"2026-02-01","day":"Mon","n":1,"s":"red"},{"d":"2026-04-01","day":"Tue","n":5,"s":"green"},{"d":"2026-05-01","day":"Tue","n":2,"s":"red"},{"d":"2026-07-01","day":"Wed","n":2,"s":"green"},{"d":"2026-10-01","day":"Wed","n":40,"s":"red"}]}'
day='{"field":"day","sort":null}'; n='{"field":"n","type":"quantitative"}'; s='{"field":"s"}'
sum='{"field":"n","type":"quantitative","aggregate":"sum"}'; date='{"field":"d","type":"temporal"}'
spec() { printf '{"mark":%s,"data":%s,"encoding":%s}' "$1" "$rows" "$2"; }
names=(stacked sideways-limit side-by-side percent line-log area point text pie donut heatmap boxplot errorbar undrawn)
specs=(
  "$(spec '"bar"' "{\"x\":$day,\"y\":$n,\"color\":$s}")"
  "{\"title\":\"Builds by day\",\"data\":$rows,\"layer\":[{\"mark\":\"bar\",\"encoding\":{\"y\":$day,\"x\":$n,\"color\":$s}},{\"mark\":\"rule\",\"encoding\":{\"x\":{\"datum\":30}}}]}"
  "$(spec '"bar"' "{\"x\":$day,\"y\":$n,\"color\":$s,\"xOffset\":$s}")"
  "$(spec '"bar"' "{\"x\":$day,\"y\":{\"field\":\"n\",\"type\":\"quantitative\",\"stack\":\"normalize\"},\"color\":$s}")"
  "$(spec '{"type":"line","point":true}' "{\"x\":$date,\"y\":{\"field\":\"n\",\"type\":\"quantitative\",\"scale\":{\"type\":\"log\"}}}")"
  "$(spec '"area"' "{\"x\":$day,\"y\":$n,\"color\":$s}")"
  "$(spec '"point"' "{\"x\":$n,\"y\":$n,\"color\":$s}")"
  "{\"data\":$rows,\"layer\":[{\"mark\":\"bar\",\"encoding\":{\"x\":$day,\"y\":$sum}},{\"mark\":\"text\",\"encoding\":{\"x\":$day,\"y\":$sum,\"text\":$sum}}]}"
  "$(spec '"arc"' "{\"theta\":$sum,\"color\":$s}")"
  "$(spec '{"type":"arc","innerRadius":40}' "{\"theta\":$sum,\"color\":$day}")"
  "$(spec '"rect"' "{\"x\":$day,\"y\":$s,\"color\":$sum}")"
  "$(spec '"boxplot"' "{\"x\":$s,\"y\":$n}")"
  "$(spec '"errorbar"' "{\"x\":$s,\"y\":$n}")"
  "$(spec '"geoshape"' '{}')"
)
