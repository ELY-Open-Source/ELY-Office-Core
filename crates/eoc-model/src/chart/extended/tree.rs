//! Groups of treemap and sunburst charts, built from several columns of names as Excel does.

/// How a treemap names its outer groups.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GroupLabels {
    None,
    Banner,
    #[default]
    Overlapping,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    /// The name stands in the first column.
    pub outer: bool,
    /// Its own value and the ones below it.
    pub size: f64,
    /// The value of its own row.
    pub own: f64,
    pub children: Vec<Branch>,
    /// Places in the source order, by which the file names points.
    pub index: usize,
}

struct Node {
    name: String,
    level: usize,
    own: f64,
    parent: Option<usize>,
}

fn collect(nodes: &[Node], children: &[Vec<usize>], list: &[usize]) -> Vec<Branch> {
    list.iter()
        .map(|&index| {
            let node = &nodes[index];
            let children = collect(nodes, children, &children[index]);
            Branch {
                name: node.name.clone(),
                outer: node.level == 0,
                size: node.own + children.iter().map(|child| child.size).sum::<f64>(),
                own: node.own,
                children,
                index,
            }
        })
        .collect()
}

/// `levels` holds the names from the outermost column inwards. A blank name continues the group
/// above it, and only neighbouring rows share a group.
pub fn branches(levels: &[Vec<Option<String>>], values: &[Option<f64>]) -> Vec<Branch> {
    if let [names] = levels {
        return listed(names, values);
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut path: Vec<Option<usize>> = vec![None; levels.len()];
    for (row, value) in values.iter().enumerate() {
        let name = |level: usize| {
            let name = levels[level].get(row).and_then(|name| name.as_deref());
            name.filter(|name| !name.is_empty())
        };
        let named = || (0..levels.len()).filter(|&level| name(level).is_some());
        let (Some(first), Some(last)) = (named().next(), named().next_back()) else {
            continue;
        };
        let mut same = true;
        for level in first..levels.len() {
            let Some(text) = name(level) else {
                path[level] = None;
                continue;
            };
            let known = path[level].filter(|&node| nodes[node].name == text);
            if same && level < last && known.is_some() {
                continue;
            }
            same = false;
            let parent = path[..level].iter().rev().find_map(|node| *node);
            path[level] = Some(nodes.len());
            nodes.push(Node {
                name: text.to_owned(),
                level,
                own: if level == last {
                    value.unwrap_or(0.).max(0.)
                } else {
                    0.
                },
                parent,
            });
        }
    }
    tree(&nodes)
}

/// In a single column a row without a value is a group of the rows below it, up to the next one.
fn listed(names: &[Option<String>], values: &[Option<f64>]) -> Vec<Branch> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut group = None;
    for (name, value) in names.iter().zip(values) {
        if value.is_none() {
            if name.is_none() {
                continue;
            }
            group = Some(nodes.len());
        }
        let parent = group.filter(|_| value.is_some());
        nodes.push(Node {
            name: name.clone().unwrap_or_default(),
            level: usize::from(parent.is_some()),
            own: value.unwrap_or(0.).max(0.),
            parent,
        });
    }
    tree(&nodes)
}

fn tree(nodes: &[Node]) -> Vec<Branch> {
    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        match node.parent {
            Some(parent) => children[parent].push(index),
            None => roots.push(index),
        }
    }
    collect(nodes, &children, &roots)
}
