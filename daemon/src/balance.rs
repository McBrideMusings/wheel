//! A tree rebalances when a pane opens or closes: the panes side by side along an axis share it
//! evenly, and a divider someone placed (`split_ratio`) stays where it is.
use std::collections::{HashMap, HashSet};
use crate::spaces::{first_pane, last_pane};
use wheel_proto::{Axis, Node};

/// The least of the tree's width or height a pane beside a placed divider may be left with.
const LEAST: f64 = 0.02;

/// Where each placed divider sits along its own axis, as a share of the whole tree, by split id.
pub(crate) type Placed = HashMap<String, f64>;

/// An area as shares of the whole tree: left, right, top, bottom.
type Area = [f64; 4];

const WHOLE: Area = [0.0, 1.0, 0.0, 1.0];

fn ends(area: Area, axis: Axis) -> (f64, f64) {
    match axis {
        Axis::Horizontal => (area[0], area[1]),
        Axis::Vertical => (area[2], area[3]),
    }
}

fn within(mut area: Area, axis: Axis, lo: f64, hi: f64) -> Area {
    let at = if axis == Axis::Horizontal { 0 } else { 2 };
    area[at] = lo;
    area[at + 1] = hi;
    area
}

/// The placed dividers of `tree` as it stands, read before a pane opens or closes.
pub(crate) fn placed(tree: &Node) -> Placed {
    fn walk(node: &Node, area: Area, out: &mut Placed) {
        let Node::Split { id, axis, ratio, placed, a, b } = node else { return };
        let (lo, hi) = ends(area, *axis);
        let at = lo + (hi - lo) * ratio;
        if *placed {
            out.insert(id.clone(), at);
        }
        walk(a, within(area, *axis, lo, at), out);
        walk(b, within(area, *axis, at, hi), out);
    }
    let mut out = Placed::new();
    walk(tree, WHOLE, &mut out);
    out
}

/// A divider named by its axis and the panes on either side of it, which outlives a rebuild.
type Between = (Axis, String, String);

fn between(axis: Axis, a: &Node, b: &Node) -> Between {
    (axis, last_pane(a).to_string(), first_pane(b).to_string())
}

/// The placed dividers of `tree` by what they lie between, read before it is rebuilt.
pub(crate) fn placed_between(tree: &Node) -> Vec<(Between, f64)> {
    fn walk(node: &Node, held: &Placed, out: &mut Vec<(Between, f64)>) {
        let Node::Split { id, axis, a, b, .. } = node else { return };
        if let Some(&at) = held.get(id) {
            out.push((between(*axis, a, b), at));
        }
        walk(a, held, out);
        walk(b, held, out);
    }
    let mut out = Vec::new();
    walk(tree, &placed(tree), &mut out);
    out
}

/// Balance a rebuilt `tree`, placing again each divider of `old` that lies between the same panes.
pub(crate) fn balance_rebuilt(tree: &mut Node, old: &[(Between, f64)]) {
    fn walk(node: &Node, old: &[(Between, f64)], out: &mut Placed) {
        let Node::Split { id, axis, a, b, .. } = node else { return };
        let here = between(*axis, a, b);
        if let Some((_, at)) = old.iter().find(|(was, _)| *was == here) {
            out.insert(id.clone(), *at);
        }
        walk(a, old, out);
        walk(b, old, out);
    }
    let mut held = Placed::new();
    walk(tree, old, &mut held);
    balance(tree, &held);
}

/// How many panes `node` puts side by side along `axis`.
fn count(node: &Node, axis: Axis) -> usize {
    match node {
        Node::Pane { .. } => 1,
        Node::Split { axis: own, a, b, .. } if *own == axis => count(a, axis) + count(b, axis),
        Node::Split { a, b, .. } => count(a, axis).max(count(b, axis)),
    }
}

/// The units of the run of `axis` splits at `node`, as weights, and the ids of the dividers
/// between them, both in order.
fn run(node: &Node, axis: Axis, weights: &mut Vec<usize>, dividers: &mut Vec<String>) {
    match node {
        Node::Split { id, axis: own, a, b, .. } if *own == axis => {
            run(a, axis, weights, dividers);
            dividers.push(id.clone());
            run(b, axis, weights, dividers);
        }
        unit => weights.push(count(unit, axis)),
    }
}

/// Give every pane along each run of splits an even share, holding the dividers in `placed` where
/// they were. A placed divider its run can no longer hold there is shared out with the rest.
pub(crate) fn balance(tree: &mut Node, placed: &Placed) {
    walk(tree, WHOLE, placed);
}

/// Even every pane of `tree`, letting go of its placed dividers.
pub(crate) fn equalize(tree: &mut Node) {
    fn release(node: &mut Node) {
        if let Node::Split { placed, a, b, .. } = node {
            *placed = false;
            release(a);
            release(b);
        }
    }
    release(tree);
    balance(tree, &Placed::new());
}

fn walk(node: &mut Node, area: Area, placed: &Placed) {
    let Node::Split { axis, .. } = node else { return };
    let axis = *axis;
    let (lo, hi) = ends(area, axis);
    let (mut weights, mut dividers) = (Vec::new(), Vec::new());
    run(node, axis, &mut weights, &mut dividers);
    // The fixed points, as (units before it, position): the run's ends and each placed divider
    // that still leaves the panes on both sides of it room.
    let mut fixed = vec![(0, lo)];
    for (index, id) in dividers.iter().enumerate() {
        let (from, start) = fixed[fixed.len() - 1];
        let least = |panes: &[usize]| LEAST * panes.iter().sum::<usize>() as f64;
        let room = start + least(&weights[from..=index])..=hi - least(&weights[index + 1..]);
        if let Some(&at) = placed.get(id).filter(|at| room.contains(at)) {
            fixed.push((index + 1, at));
        }
    }
    let kept: HashSet<&str> = fixed[1..].iter().map(|(units, _)| dividers[units - 1].as_str()).collect();
    fixed.push((weights.len(), hi));
    let mut at = HashMap::new();
    for pair in fixed.windows(2) {
        let ((from, start), (to, end)) = (pair[0], pair[1]);
        let total: usize = weights[from..to].iter().sum();
        let mut before = 0;
        for unit in from..to {
            before += weights[unit];
            if unit < dividers.len() {
                let position = if unit + 1 == to { end } else { start + (end - start) * before as f64 / total as f64 };
                at.insert(dividers[unit].clone(), position);
            }
        }
    }
    apply(node, axis, area, &at, &kept, placed);
}

/// Write the ratios that put the run's dividers at `at`, leaving placed only those in `kept`,
/// then balance what hangs off the run.
fn apply(node: &mut Node, run: Axis, area: Area, at: &HashMap<String, f64>, kept: &HashSet<&str>, placed: &Placed) {
    match node {
        Node::Split { id, axis, ratio, placed: flag, a, b } if *axis == run => {
            *flag = kept.contains(id.as_str());
            let (lo, hi) = ends(area, run);
            let position = at[id.as_str()];
            *ratio = (position - lo) / (hi - lo);
            apply(a, run, within(area, run, lo, position), at, kept, placed);
            apply(b, run, within(area, run, position, hi), at, kept, placed);
        }
        unit => walk(unit, area, placed),
    }
}

#[cfg(test)]
mod tests {
    use crate::spaces::{move_pane, place, remove, set_ratio, split, Placement, Removal};
    use wheel_proto::{Axis, Dir, Node, PaneKind};

    fn leaf(id: &str) -> Node {
        Node::Pane {
            id: id.into(),
            status: None,
            work: None,
            name: None,
            title: None,
            quiet: false,
            pinned: false,
            cwd: None,
            kind: PaneKind::empty(),
        }
    }

    /// Each pane's left, width, top and height as thousandths of the tree.
    fn rects(node: &Node) -> Vec<(String, [i64; 4])> {
        fn walk(node: &Node, [x, w, y, h]: [f64; 4], out: &mut Vec<(String, [i64; 4])>) {
            match node {
                Node::Pane { id, .. } => out.push((id.clone(), [x, w, y, h].map(|v| (v * 1000.0).round() as i64))),
                Node::Split { axis: Axis::Horizontal, ratio, a, b, .. } => {
                    walk(a, [x, w * ratio, y, h], out);
                    walk(b, [x + w * ratio, w * (1.0 - ratio), y, h], out);
                }
                Node::Split { ratio, a, b, .. } => {
                    walk(a, [x, w, y, h * ratio], out);
                    walk(b, [x, w, y + h * ratio, h * (1.0 - ratio)], out);
                }
            }
        }
        let mut out = Vec::new();
        walk(node, [0.0, 1.0, 0.0, 1.0], &mut out);
        out
    }

    fn widths(node: &Node) -> Vec<i64> {
        rects(node).iter().map(|(_, r)| r[1]).collect()
    }

    fn heights_of(node: &Node, panes: &[&str]) -> Vec<i64> {
        rects(node).iter().filter(|(id, _)| panes.contains(&id.as_str())).map(|(_, r)| r[3]).collect()
    }

    /// The recording this copies: two columns split into thirds, then the right one into rows.
    #[test]
    fn opening_a_pane_evens_the_panes_along_its_axis_only() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        split(&mut root, "p2", Dir::Right, "x2", "p3");
        assert_eq!(widths(&root), [333, 333, 333]);
        split(&mut root, "p3", Dir::Down, "x3", "p4");
        split(&mut root, "p4", Dir::Down, "x4", "p5");
        split(&mut root, "p5", Dir::Down, "x5", "p6");
        assert_eq!(widths(&root), [333, 333, 333, 333, 333, 333]);
        assert_eq!(heights_of(&root, &["p3", "p4", "p5", "p6"]), [250, 250, 250, 250]);
    }

    #[test]
    fn closing_a_pane_evens_the_rest() {
        let mut root = leaf("p1");
        for n in 2..=4 {
            split(&mut root, &format!("p{}", n - 1), Dir::Right, &format!("x{n}"), &format!("p{n}"));
        }
        let Removal::Removed { rest, .. } = remove(root, "p2") else { panic!("removed") };
        assert_eq!(widths(&rest), [333, 333, 333]);
    }

    #[test]
    fn a_placed_divider_stays_put_while_the_others_share_what_is_left() {
        // The inner divider of three columns, so its split's own area moves under it.
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        split(&mut root, "p2", Dir::Right, "x2", "p3");
        assert!(set_ratio(&mut root, "x2", 0.7));
        // p2 now ends at 1/3 + 2/3 × 0.7 = 0.8.
        split(&mut root, "p1", Dir::Right, "x3", "p4");
        assert_eq!(widths(&root), [267, 267, 267, 200]);
        split(&mut root, "p3", Dir::Right, "x4", "p5");
        assert_eq!(widths(&root), [267, 267, 267, 100, 100]);
        let Removal::Removed { rest, .. } = remove(root, "p4") else { panic!("removed") };
        assert_eq!(widths(&rest), [400, 400, 100, 100]);
    }

    #[test]
    fn a_placed_divider_with_no_room_left_is_shared_out() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        split(&mut root, "p2", Dir::Right, "x2", "p3");
        assert!(set_ratio(&mut root, "x1", 0.9));
        assert!(set_ratio(&mut root, "x2", 0.9));
        let Removal::Removed { rest, .. } = remove(root, "p1") else { panic!("removed") };
        assert_eq!(widths(&rest), [500, 500]);
    }

    #[test]
    fn a_placed_divider_is_let_go_before_the_panes_beside_it_get_too_narrow() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        assert!(set_ratio(&mut root, "x1", 0.9));
        for n in 3..=6 {
            split(&mut root, "p2", Dir::Right, &format!("x{n}"), &format!("p{n}"));
        }
        // Five panes still fit in the tenth right of the divider; a sixth does not.
        assert_eq!(widths(&root), [900, 20, 20, 20, 20, 20]);
        split(&mut root, "p2", Dir::Right, "x7", "p7");
        assert_eq!(widths(&root), [143; 7]);
    }

    #[test]
    fn a_divider_shared_out_is_no_longer_placed() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        split(&mut root, "p2", Dir::Right, "x2", "p3");
        assert!(set_ratio(&mut root, "x1", 0.9));
        assert!(set_ratio(&mut root, "x2", 0.9));
        let Removal::Removed { mut rest, .. } = remove(root, "p1") else { panic!("removed") };
        split(&mut rest, "p3", Dir::Right, "x3", "p4");
        assert_eq!(widths(&rest), [333, 333, 333]);
    }

    #[test]
    fn a_rebuilding_placement_keeps_a_divider_between_the_same_panes() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        assert!(set_ratio(&mut root, "x1", 0.7));
        assert!(place(&mut root, "p2", Placement::MainStack, None, "x2", "p3").is_some());
        assert_eq!(widths(&root), [700, 300, 300]);
    }

    #[test]
    fn moving_a_pane_evens_both_places() {
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x1", "p2");
        split(&mut root, "p2", Dir::Right, "x2", "p3");
        move_pane(&mut root, "p3", "p1", Dir::Down, "x3").unwrap();
        assert_eq!(widths(&root), [500, 500, 500]);
        assert_eq!(heights_of(&root, &["p1", "p3"]), [500, 500]);
    }
}
