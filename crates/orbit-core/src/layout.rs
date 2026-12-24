//! Window layout: a tiled split tree plus a stack of floats. Each float has
//! its own layout, so floats can hold splits and nest to any depth.

pub type ViewId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// Children side by side.
    Vertical,
    /// Children stacked.
    Horizontal,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Leaf(ViewId),
    Split { dir: Dir, children: Vec<Node> },
}

/// Float position and size as percentages of the parent area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloatRect {
    pub x_pct: u16,
    pub y_pct: u16,
    pub w_pct: u16,
    pub h_pct: u16,
}

impl FloatRect {
    pub fn centered(w_pct: u16, h_pct: u16) -> Self {
        FloatRect {
            x_pct: (100 - w_pct) / 2,
            y_pct: (100 - h_pct) / 2,
            w_pct,
            h_pct,
        }
    }

    fn resolve(&self, area: Rect) -> Rect {
        let pct = |total: u16, p: u16| ((total as u32 * p as u32) / 100) as u16;
        Rect {
            x: area.x + pct(area.w, self.x_pct),
            y: area.y + pct(area.h, self.y_pct),
            w: pct(area.w, self.w_pct).max(3),
            h: pct(area.h, self.h_pct).max(3),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Float {
    pub rect: FloatRect,
    pub layout: Box<Layout>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub root: Node,
    pub floats: Vec<Float>,
}

/// A view's place on screen; `floating` views get a border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub view: ViewId,
    pub rect: Rect,
    pub floating: bool,
}

impl Layout {
    pub fn new(view: ViewId) -> Self {
        Layout {
            root: Node::Leaf(view),
            floats: Vec::new(),
        }
    }

    /// Splits the leaf holding `target` (anywhere, floats included), putting
    /// `new_view` after it. Returns false if `target` isn't in this layout.
    pub fn split(&mut self, target: ViewId, new_view: ViewId, dir: Dir) -> bool {
        for f in self.floats.iter_mut().rev() {
            if f.layout.split(target, new_view, dir) {
                return true;
            }
        }
        split_node(&mut self.root, target, new_view, dir)
    }

    /// Removes a view. Returns false if it's the last tiled view.
    pub fn close(&mut self, view: ViewId) -> bool {
        for i in (0..self.floats.len()).rev() {
            if self.floats[i].layout.contains(view) {
                if !self.floats[i].layout.close(view) {
                    // Last view of this float: drop it, keep its nested floats.
                    let f = self.floats.remove(i);
                    for (k, nested) in f.layout.floats.into_iter().enumerate() {
                        self.floats.insert(i + k, nested);
                    }
                }
                return true;
            }
        }
        if self.root == Node::Leaf(view) {
            return false;
        }
        remove_node(&mut self.root, view);
        true
    }

    /// Opens a float holding `view`, inside the innermost float containing
    /// `parent_view` (or at the top level when `parent_view` is tiled).
    pub fn open_float(&mut self, parent_view: ViewId, rect: FloatRect, view: ViewId) {
        for f in self.floats.iter_mut().rev() {
            if f.layout.contains(parent_view) {
                f.layout.open_float(parent_view, rect, view);
                return;
            }
        }
        self.floats.push(Float {
            rect,
            layout: Box::new(Layout::new(view)),
        });
    }

    pub fn contains(&self, view: ViewId) -> bool {
        self.views().contains(&view)
    }

    /// All views, tiled first then floats in stacking order.
    pub fn views(&self) -> Vec<ViewId> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        for f in &self.floats {
            out.extend(f.layout.views());
        }
        out
    }

    /// Only the views in the tiled tree (not floats).
    pub fn tiled_views(&self) -> Vec<ViewId> {
        let mut out = Vec::new();
        collect(&self.root, &mut out);
        out
    }

    pub fn compute(&self, area: Rect) -> Vec<Placed> {
        let mut out = Vec::new();
        self.compute_into(area, false, &mut out);
        out
    }

    fn compute_into(&self, area: Rect, floating: bool, out: &mut Vec<Placed>) {
        place(&self.root, area, floating, out);
        for f in &self.floats {
            f.layout.compute_into(f.rect.resolve(area), true, out);
        }
    }

    /// Keeps only `view` in the tiled tree and drops floats.
    pub fn only(&mut self, view: ViewId) {
        self.root = Node::Leaf(view);
        self.floats.clear();
    }
}

fn collect(n: &Node, out: &mut Vec<ViewId>) {
    match n {
        Node::Leaf(v) => out.push(*v),
        Node::Split { children, .. } => children.iter().for_each(|c| collect(c, out)),
    }
}

fn split_node(n: &mut Node, target: ViewId, new_view: ViewId, dir: Dir) -> bool {
    match n {
        Node::Leaf(v) if *v == target => {
            *n = Node::Split {
                dir,
                children: vec![Node::Leaf(target), Node::Leaf(new_view)],
            };
            true
        }
        Node::Leaf(_) => false,
        Node::Split { dir: d, children } => {
            for i in 0..children.len() {
                if children[i] == Node::Leaf(target) && *d == dir {
                    children.insert(i + 1, Node::Leaf(new_view));
                    return true;
                }
                if split_node(&mut children[i], target, new_view, dir) {
                    return true;
                }
            }
            false
        }
    }
}

fn remove_node(n: &mut Node, view: ViewId) {
    if let Node::Split { children, .. } = n {
        children.retain(|c| *c != Node::Leaf(view));
        for c in children.iter_mut() {
            remove_node(c, view);
        }
        if children.len() == 1 {
            *n = children.pop().unwrap();
        }
    }
}

fn place(n: &Node, area: Rect, floating: bool, out: &mut Vec<Placed>) {
    match n {
        Node::Leaf(v) => out.push(Placed {
            view: *v,
            rect: area,
            floating,
        }),
        Node::Split { dir, children } => {
            let count = children.len() as u16;
            let total = match dir {
                Dir::Vertical => area.w,
                Dir::Horizontal => area.h,
            };
            let mut offset = 0;
            for (i, c) in children.iter().enumerate() {
                let i = i as u16;
                let size = if i + 1 == count {
                    total - offset
                } else {
                    total / count
                };
                let rect = match dir {
                    // one column for the separator between side-by-side views
                    Dir::Vertical => Rect {
                        x: area.x + offset,
                        y: area.y,
                        w: if i + 1 == count {
                            size
                        } else {
                            size.saturating_sub(1)
                        },
                        h: area.h,
                    },
                    // and one row between stacked ones (floats have borders)
                    Dir::Horizontal => Rect {
                        x: area.x,
                        y: area.y + offset,
                        w: area.w,
                        h: if i + 1 == count || floating {
                            size
                        } else {
                            size.saturating_sub(1)
                        },
                    },
                };
                place(c, rect, floating, out);
                offset += size;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 20,
    };

    #[test]
    fn split_then_compute() {
        let mut l = Layout::new(1);
        assert!(l.split(1, 2, Dir::Vertical));
        assert!(l.split(2, 3, Dir::Horizontal));
        let p = l.compute(AREA);
        assert_eq!(p.len(), 3);
        assert_eq!(
            p[0].rect,
            Rect {
                x: 0,
                y: 0,
                w: 39,
                h: 20
            }
        );
        assert_eq!(
            p[1].rect,
            Rect {
                x: 40,
                y: 0,
                w: 40,
                h: 9
            }
        );
        assert_eq!(
            p[2].rect,
            Rect {
                x: 40,
                y: 10,
                w: 40,
                h: 10
            }
        );
        assert!(l.close(3));
        assert!(l.close(2));
        assert!(!l.close(1), "last tiled view can't close");
        assert_eq!(l.root, Node::Leaf(1));
    }

    #[test]
    fn nested_float_compute() {
        let mut l = Layout::new(1);
        l.open_float(1, FloatRect::centered(50, 50), 2);
        l.open_float(2, FloatRect::centered(50, 50), 3);
        l.split(3, 4, Dir::Vertical);
        let p = l.compute(AREA);
        let views: Vec<_> = p.iter().map(|x| (x.view, x.floating)).collect();
        assert_eq!(views, vec![(1, false), (2, true), (3, true), (4, true)]);
        assert_eq!(
            p[1].rect,
            Rect {
                x: 20,
                y: 5,
                w: 40,
                h: 10
            }
        );
        assert_eq!(
            p[2].rect.x, 30,
            "nested float is centred inside its parent float"
        );
        assert!(l.close(2));
        assert_eq!(
            l.views(),
            vec![1, 3, 4],
            "closing outer float view keeps nested float"
        );
    }
}
