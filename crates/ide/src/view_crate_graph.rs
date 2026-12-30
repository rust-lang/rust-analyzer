use dot::{Id, LabelText};
use ide_db::{
    FxIndexMap, RootDatabase,
    base_db::{
        BuiltCrateData, BuiltDependency, Crate, ExtraCrateData, SourceDatabase, all_crates,
        salsa::plumbing::AsId,
    },
};

// Feature: View Crate Graph
//
// Renders the currently loaded crate graph. The full view also includes dependencies
// outside the workspace.
//
// | Editor  | Action Name |
// |---------|-------------|
// | VS Code | **rust-analyzer: View Crate Graph** |
pub(crate) fn view_crate_graph(db: &RootDatabase, full: bool) -> String {
    crate_graph(db, full).render()
}

pub(crate) fn view_crate_graph_with_reduction(
    db: &RootDatabase,
    full: bool,
) -> (String, Option<String>) {
    let mut graph = crate_graph(db, full);
    let dot = graph.render();
    graph.reduced_edges = graph.transitive_reduction();
    let reduced = graph.reduced_edges.as_ref().map(|_| graph.render());
    (dot, reduced)
}

fn crate_graph(db: &RootDatabase, full: bool) -> DotCrateGraph<'_> {
    let all_crates = all_crates(db);
    let crates_to_render = all_crates
        .iter()
        .copied()
        .map(|krate| (krate, (krate.data(db), krate.extra_data(db))))
        .filter(|(_, (crate_data, _))| {
            if full {
                true
            } else {
                // Only render workspace crates
                let root_id = db.file_source_root(crate_data.root_file_id).source_root_id(db);
                !db.source_root(root_id).source_root(db).is_library
            }
        })
        .collect();
    DotCrateGraph { crates_to_render, reduced_edges: None }
}

struct DotCrateGraph<'db> {
    crates_to_render: FxIndexMap<Crate, (&'db BuiltCrateData, &'db ExtraCrateData)>,
    reduced_edges: Option<Vec<Edge<'db>>>,
}

type Edge<'a> = (Crate, &'a BuiltDependency);

impl<'db> DotCrateGraph<'db> {
    fn render(&self) -> String {
        let mut dot = Vec::new();
        dot::render(self, &mut dot).unwrap();
        String::from_utf8(dot).unwrap()
    }

    fn transitive_reduction(&self) -> Option<Vec<Edge<'db>>> {
        let nodes = &self.crates_to_render;
        // Dependencies precede their users, so row u needs only bits 0..=u.
        // Check the whole budget before allocating any rows.
        const MAX_WORDS: usize = 64 * 1024 * 1024 / size_of::<u64>();
        (0..nodes.len()).try_fold(MAX_WORDS, |left, u| left.checked_sub(u / 64 + 1))?;

        let mut incoming = vec![Vec::new(); nodes.len()];
        for (u, (_, (data, _))) in nodes.iter().enumerate() {
            for dep in &data.dependencies {
                let Some(v) = nodes.get_index_of(&dep.crate_id) else { continue };
                if v >= u {
                    return None;
                }
                incoming[v].push((u, dep));
            }
        }

        // If u -> w -> v, then w has a larger index than v. Visiting targets in
        // descending order puts w before v for every source without sorting.
        let mut outgoing = vec![Vec::new(); nodes.len()];
        for (v, sources) in incoming.into_iter().enumerate().rev() {
            for (u, dep) in sources {
                outgoing[u].push((v, dep));
            }
        }

        let mut reach: Vec<Vec<u64>> = Vec::with_capacity(nodes.len());
        let mut kept = Vec::new();
        for (u, (&krate, deps)) in nodes.keys().zip(outgoing).enumerate() {
            let mut row = vec![0_u64; u / 64 + 1];
            row[u / 64] |= 1_u64 << (u % 64);
            for (v, dep) in deps {
                if row[v / 64] & (1_u64 << (v % 64)) != 0 {
                    continue;
                }
                kept.push((krate, dep));
                for (dst, &src) in row.iter_mut().zip(&reach[v]) {
                    *dst |= src;
                }
            }
            reach.push(row);
        }
        Some(kept)
    }
}

impl<'a> dot::GraphWalk<'a, Crate, Edge<'a>> for DotCrateGraph<'_> {
    fn nodes(&'a self) -> dot::Nodes<'a, Crate> {
        self.crates_to_render.keys().copied().collect()
    }

    fn edges(&'a self) -> dot::Edges<'a, Edge<'a>> {
        if let Some(edges) = &self.reduced_edges {
            return edges.as_slice().into();
        }
        self.crates_to_render
            .iter()
            .flat_map(|(krate, (crate_data, _))| {
                crate_data
                    .dependencies
                    .iter()
                    .filter(|dep| self.crates_to_render.contains_key(&dep.crate_id))
                    .map(move |dep| (*krate, dep))
            })
            .collect()
    }

    fn source(&'a self, edge: &Edge<'a>) -> Crate {
        edge.0
    }

    fn target(&'a self, edge: &Edge<'a>) -> Crate {
        edge.1.crate_id
    }
}

impl<'a> dot::Labeller<'a, Crate, Edge<'a>> for DotCrateGraph<'_> {
    fn graph_id(&'a self) -> Id<'a> {
        Id::new("rust_analyzer_crate_graph").unwrap()
    }

    fn node_id(&'a self, n: &Crate) -> Id<'a> {
        let id = n.as_id().index();
        Id::new(format!("_{id:?}")).unwrap()
    }

    fn node_shape(&'a self, _node: &Crate) -> Option<LabelText<'a>> {
        Some(LabelText::LabelStr("box".into()))
    }

    fn node_label(&'a self, n: &Crate) -> LabelText<'a> {
        let name = self.crates_to_render[n]
            .1
            .display_name
            .as_ref()
            .map_or("(unnamed crate)", |name| name.as_str());
        LabelText::LabelStr(name.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::fixture;

    #[test]
    fn skips_reduction_if_the_crate_order_is_stale() {
        let (analysis, _) = fixture::file(
            r#"
//- /a.rs crate:a deps:b
//- /b.rs crate:b
"#,
        );
        let mut graph = super::crate_graph(&analysis.db, false);
        graph.crates_to_render.reverse();
        assert!(graph.transitive_reduction().is_none());
        assert_eq!(graph.render().matches(" -> ").count(), 1);
    }

    #[test]
    fn reduces_shortcuts_and_parallel_edges_only_for_display() {
        let (analysis, _) = fixture::file(
            r#"
//- /a.rs crate:a deps:c,b,b
//- /b.rs crate:b deps:c
//- /c.rs crate:c
//- /d.rs crate:d
"#,
        );
        let dot = analysis.view_crate_graph(false).unwrap();
        assert_eq!(dot.matches(" -> ").count(), 4);
        let (original, reduced) = analysis.view_crate_graph_with_reduction(false).unwrap();
        assert_eq!(original, dot);
        let reduced = reduced.unwrap();
        assert_eq!(reduced.matches(" -> ").count(), 2);
        let id = |name: &str| {
            let label = format!("[label=\"{name}\"]");
            dot.lines().find_map(|line| line.trim().split_once(&label)).unwrap().0
        };
        assert!(reduced.contains(&format!("{} -> {}[", id("a"), id("b"))));
        assert!(reduced.contains(&format!("{} -> {}[", id("b"), id("c"))));
        assert!(reduced.contains("[label=\"d\"]"));
    }

    #[test]
    fn hidden_crates_cannot_provide_alternate_paths() {
        let (analysis, _) = fixture::file(
            r#"
//- /a.rs crate:a deps:c,b
//- /c.rs crate:c
//- /lib/b.rs crate:b deps:c new_source_root:library
"#,
        );
        let (workspace, reduced) = analysis.view_crate_graph_with_reduction(false).unwrap();
        assert_eq!(workspace.matches(" -> ").count(), 1);
        assert_eq!(reduced.unwrap(), workspace);
        let (full, reduced) = analysis.view_crate_graph_with_reduction(true).unwrap();
        assert_eq!(full.matches(" -> ").count(), 3);
        assert_eq!(reduced.unwrap().matches(" -> ").count(), 2);
    }
}
