# ADR-0082: Charts are a subset of Vega-Lite laid out by one crate

A ```` ```chart ```` block, and the page `Chart` component, hold a Vega-Lite object. `wheel-charts` (`charts/`) reads the subset it draws and returns positioned shapes: rectangles, lines, polygons, circles, text, a legend and one labelled area per drawn value. The Mac paints them with GPUI and the iPhone with SwiftUI's `Canvas`. A block that uses anything outside the subset shows its source and names that part; the subset grows.

The crate has no platform, fonts or theme. It estimates text widths, and a colour is either a value or a role (grid, axis, text, dim) each app fills from its own theme. The series colours are its one table.

This is the exception to ADR-0067's "drawing is not shared": a chart's geometry is the chart's meaning, and two layout engines would draw the same block differently. It supersedes ADR-0032 for `Chart`, whose props are the Vega-Lite object rather than SwiftUI's initializer arguments.

Vega-Lite is the format because agents already write it. Plotters places linear ticks; its drawing backend is not used, since it gives integer coordinates and fixed colours, and label thinning, the legend and accessibility need each value. charton, kuva and charts-rs take no Vega-Lite input and hand back no shapes. Swift Charts draws on Apple platforms only and gpui-component's plot layer on the Mac only.
