use std::env::temp_dir;

use base_db::{CrateGraphBuilder, ProcMacroPaths, TargetKind};
use cargo_metadata::Metadata;
use cfg::{CfgAtom, CfgDiff};
use expect_test::{ExpectFile, expect_file};
use intern::{Symbol, sym};
use paths::{AbsPath, AbsPathBuf, Utf8Path, Utf8PathBuf};
use rustc_hash::FxHashMap;
use serde::de::DeserializeOwned;
use span::FileId;

use crate::{
    CargoWorkspace, CfgOverrides, ManifestPath, ProjectJson, ProjectJsonData, ProjectWorkspace,
    RustSourceWorkspaceConfig, Sysroot, WorkspaceBuildScripts, sysroot::RustLibSrcWorkspace,
    workspace::ProjectWorkspaceKind,
};

fn load_cargo(file: &str) -> (CrateGraphBuilder, ProcMacroPaths) {
    let project_workspace = load_workspace_from_metadata(file);
    to_crate_graph(project_workspace, &mut Default::default())
}

fn load_cargo_with_overrides(
    file: &str,
    cfg_overrides: CfgOverrides,
) -> (CrateGraphBuilder, ProcMacroPaths) {
    let project_workspace =
        ProjectWorkspace { cfg_overrides, ..load_workspace_from_metadata(file) };
    to_crate_graph(project_workspace, &mut Default::default())
}

fn load_workspace_from_metadata(file: &str) -> ProjectWorkspace {
    let meta: Metadata = get_test_json_file(file);
    let manifest_path =
        ManifestPath::try_from(AbsPathBuf::try_from(meta.workspace_root.clone()).unwrap()).unwrap();
    let cargo_workspace = CargoWorkspace::new(meta, manifest_path, Default::default(), false);
    ProjectWorkspace {
        kind: ProjectWorkspaceKind::Cargo {
            cargo: cargo_workspace,
            build_scripts: WorkspaceBuildScripts::default(),
            rustc: Err(None),
            error: None,
        },
        cfg_overrides: Default::default(),
        sysroot: Sysroot::empty(),
        rustc_cfg: Vec::new(),
        toolchain: None,
        target: Err("target_data_layout not loaded".into()),
        extra_includes: Vec::new(),
        set_test: true,
    }
}

fn load_rust_project(file: &str) -> (CrateGraphBuilder, ProcMacroPaths) {
    let data = get_test_json_file(file);
    let project = rooted_project_json(data);
    let sysroot = Sysroot::empty();
    let project_workspace = ProjectWorkspace {
        kind: ProjectWorkspaceKind::Json(project),
        sysroot,
        rustc_cfg: Vec::new(),
        toolchain: None,
        target: Err("test has no target data".into()),
        cfg_overrides: Default::default(),
        extra_includes: Vec::new(),
        set_test: true,
    };
    to_crate_graph(project_workspace, &mut Default::default())
}

fn get_test_json_file<T: DeserializeOwned>(file: &str) -> T {
    let file = get_test_path(file);
    let data = std::fs::read_to_string(file).unwrap();
    let mut json = data.parse::<serde_json::Value>().unwrap();
    fixup_paths(&mut json);
    return serde_json::from_value(json).unwrap();

    fn fixup_paths(val: &mut serde_json::Value) {
        match val {
            serde_json::Value::String(s) => replace_root(s, true),
            serde_json::Value::Array(vals) => vals.iter_mut().for_each(fixup_paths),
            serde_json::Value::Object(kvals) => kvals.values_mut().for_each(fixup_paths),
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
        }
    }
}

fn replace_cargo(s: &mut String) {
    let path = toolchain::Tool::Cargo.path().to_string().escape_debug().collect::<String>();
    *s = s.replace(&path, "$CARGO$");
}

fn replace_root(s: &mut String, direction: bool) {
    if direction {
        let root = if cfg!(windows) { r#"C:\\ROOT\"# } else { "/ROOT/" };
        *s = s.replace("$ROOT$", root)
    } else {
        let root = if cfg!(windows) { r#"C:\\\\ROOT\\"# } else { "/ROOT/" };
        *s = s.replace(root, "$ROOT$")
    }
}

fn get_test_path(file: &str) -> Utf8PathBuf {
    let base = Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    base.join("test_data").join(file)
}

fn rooted_project_json(data: ProjectJsonData) -> ProjectJson {
    let mut root = "$ROOT$".to_owned();
    replace_root(&mut root, true);
    let path = Utf8Path::new(&root);
    let base = AbsPath::assert(path);
    ProjectJson::new(None, base, data)
}

fn to_crate_graph(
    project_workspace: ProjectWorkspace,
    file_map: &mut FxHashMap<AbsPathBuf, FileId>,
) -> (CrateGraphBuilder, ProcMacroPaths) {
    project_workspace.to_crate_graph(
        &mut {
            |path| {
                let len = file_map.len() + 1;
                Some(*file_map.entry(path.to_path_buf()).or_insert(FileId::from_raw(len as u32)))
            }
        },
        &Default::default(),
    )
}

fn check_crate_graph(crate_graph: CrateGraphBuilder, expect: ExpectFile) {
    let mut crate_graph = format!("{crate_graph:#?}");

    replace_root(&mut crate_graph, false);
    replace_cargo(&mut crate_graph);
    expect.assert_eq(&crate_graph);
}

#[test]
fn cargo_hello_world_project_model_with_wildcard_overrides() {
    let cfg_overrides = CfgOverrides {
        global: CfgDiff::new(Vec::new(), vec![CfgAtom::Flag(sym::test)]),
        selective: Default::default(),
    };
    let (crate_graph, _proc_macros) =
        load_cargo_with_overrides("hello-world-metadata.json", cfg_overrides);
    check_crate_graph(
        crate_graph,
        expect_file![
            "../test_data/output/cargo_hello_world_project_model_with_wildcard_overrides.txt"
        ],
    )
}

#[test]
fn cargo_hello_world_project_model_with_selective_overrides() {
    let cfg_overrides = CfgOverrides {
        global: Default::default(),
        selective: std::iter::once((
            "libc".to_owned(),
            CfgDiff::new(Vec::new(), vec![CfgAtom::Flag(sym::test)]),
        ))
        .collect(),
    };
    let (crate_graph, _proc_macros) =
        load_cargo_with_overrides("hello-world-metadata.json", cfg_overrides);
    check_crate_graph(
        crate_graph,
        expect_file![
            "../test_data/output/cargo_hello_world_project_model_with_selective_overrides.txt"
        ],
    )
}

#[test]
fn cargo_hello_world_project_model() {
    let (crate_graph, _proc_macros) = load_cargo("hello-world-metadata.json");
    check_crate_graph(
        crate_graph,
        expect_file!["../test_data/output/cargo_hello_world_project_model.txt"],
    )
}

#[test]
fn cargo_build_script_uses_host_cfg() {
    let mut workspace = load_workspace_from_metadata("ripgrep-metadata.json");
    let target_only = CfgAtom::Flag(Symbol::intern("target_only"));
    let host_only = CfgAtom::Flag(Symbol::intern("host_only"));
    let ProjectWorkspaceKind::Cargo { cargo, .. } = &mut workspace.kind else { unreachable!() };
    cargo.host_cfg = Some(vec![host_only.clone()]);
    workspace.rustc_cfg.push(target_only.clone());
    let (graph, _) = to_crate_graph(workspace, &mut Default::default());

    let mut has_build_script = false;
    let mut has_proc_macro = false;
    let mut has_target_crate = false;
    for id in graph.iter() {
        let krate = &graph[id];
        if krate.basic.target_kind == TargetKind::BuildScript {
            has_build_script = true;
            assert!(!krate.cfg_options.check_atom(&target_only));
            assert!(krate.cfg_options.check_atom(&host_only));
        } else if krate.basic.target_kind == (TargetKind::Lib { is_proc_macro: true }) {
            has_proc_macro = true;
            assert!(krate.cfg_options.check_atom(&target_only));
            assert!(!krate.cfg_options.check_atom(&host_only));
        } else if krate.basic.target_kind == TargetKind::Bin {
            has_target_crate = true;
            assert!(krate.cfg_options.check_atom(&target_only));
            assert!(!krate.cfg_options.check_atom(&host_only));
        }
    }
    assert!(has_build_script && has_proc_macro && has_target_crate);
}

#[test]
fn cargo_build_script_falls_back_when_host_cfg_is_unavailable() {
    let mut workspace = load_workspace_from_metadata("ripgrep-metadata.json");
    let target_only = CfgAtom::Flag(Symbol::intern("target_only"));
    workspace.rustc_cfg.push(target_only.clone());
    let (graph, _) = to_crate_graph(workspace, &mut Default::default());
    let build =
        graph.iter().find(|&id| graph[id].basic.target_kind == TargetKind::BuildScript).unwrap();
    assert!(graph[build].cfg_options.check_atom(&target_only));
}

#[test]
fn cargo_build_dependencies_use_host_cfg() {
    let mut workspace = load_workspace_from_metadata("ripgrep-metadata.json");
    let target_only = CfgAtom::Flag(Symbol::intern("target_only"));
    let host_only = CfgAtom::Flag(Symbol::intern("host_only"));
    let ProjectWorkspaceKind::Cargo { cargo, .. } = &mut workspace.kind else { unreachable!() };
    cargo.host_cfg = Some(vec![host_only.clone()]);
    workspace.rustc_cfg.push(target_only.clone());

    let (graph, _) = to_crate_graph(workspace, &mut Default::default());
    let build =
        graph.iter().find(|&id| graph[id].basic.target_kind == TargetKind::BuildScript).unwrap();
    let bin = graph
        .iter()
        .find(|&id| {
            graph[id].basic.target_kind == TargetKind::Bin
                && graph[id]
                    .extra
                    .display_name
                    .as_ref()
                    .is_some_and(|name| name.to_string() == "rg")
        })
        .unwrap();
    let dep = |id, name: &str| {
        graph[id]
            .basic
            .dependencies
            .iter()
            .find(|dep| dep.name.to_string() == name)
            .unwrap()
            .crate_id
    };
    let host_clap = dep(build, "clap");
    let target_clap = dep(bin, "clap");
    assert_ne!(host_clap, target_clap);
    assert!(graph[host_clap].cfg_options.check_atom(&host_only));
    assert!(!graph[host_clap].cfg_options.check_atom(&target_only));
    assert!(graph[target_clap].cfg_options.check_atom(&target_only));
    assert!(!graph[target_clap].cfg_options.check_atom(&host_only));

    let host_bitflags = dep(host_clap, "bitflags");
    let target_bitflags = dep(target_clap, "bitflags");
    assert_ne!(host_bitflags, target_bitflags);
    assert!(graph[host_bitflags].cfg_options.check_atom(&host_only));
    assert!(graph[target_bitflags].cfg_options.check_atom(&target_only));
}

#[test]
fn cargo_build_script_uses_host_sysroot() {
    let mut workspace = load_workspace_from_metadata("ripgrep-metadata.json");
    let mut sysroot = Sysroot::discover(
        AbsPath::assert(Utf8Path::new(env!("CARGO_MANIFEST_DIR"))),
        &Default::default(),
    );
    let loaded = sysroot
        .load_workspace(&RustSourceWorkspaceConfig::default_cargo(), false, &|_| ())
        .expect("rust source workspace is required");
    sysroot.set_workspace(loaded);
    workspace.sysroot = sysroot;

    let target_only = CfgAtom::Flag(Symbol::intern("target_only"));
    let host_only = CfgAtom::Flag(Symbol::intern("host_only"));
    workspace.rustc_cfg.push(target_only.clone());
    let ProjectWorkspaceKind::Cargo { cargo, .. } = &mut workspace.kind else { unreachable!() };
    cargo.host_cfg = Some(vec![host_only.clone()]);

    let (graph, _) = to_crate_graph(workspace, &mut Default::default());
    let build =
        graph.iter().find(|&id| graph[id].basic.target_kind == TargetKind::BuildScript).unwrap();
    let bin = graph.iter().find(|&id| graph[id].basic.target_kind == TargetKind::Bin).unwrap();
    let std_dep = |id| {
        graph[id]
            .basic
            .dependencies
            .iter()
            .find(|dep| dep.name.to_string() == "std")
            .unwrap()
            .crate_id
    };
    let host_std = &graph[std_dep(build)].cfg_options;
    let target_std = &graph[std_dep(bin)].cfg_options;
    assert!(host_std.check_atom(&host_only));
    assert!(!host_std.check_atom(&target_only));
    assert!(target_std.check_atom(&target_only));
    assert!(!target_std.check_atom(&host_only));

    let host_clap = graph[build]
        .basic
        .dependencies
        .iter()
        .find(|dep| dep.name.to_string() == "clap")
        .unwrap()
        .crate_id;
    let host_clap_std = &graph[std_dep(host_clap)].cfg_options;
    assert!(host_clap_std.check_atom(&host_only));
    assert!(!host_clap_std.check_atom(&target_only));
}

#[test]
fn rust_project_hello_world_project_model() {
    let (crate_graph, _proc_macros) = load_rust_project("hello-world-project.json");
    check_crate_graph(
        crate_graph,
        expect_file!["../test_data/output/rust_project_hello_world_project_model.txt"],
    );
}

#[test]
fn rust_project_labeled_project_model() {
    // This just needs to parse.
    _ = load_rust_project("labeled-project.json");
}

#[test]
fn rust_project_cfg_groups() {
    let (crate_graph, _proc_macros) = load_rust_project("cfg-groups.json");
    check_crate_graph(crate_graph, expect_file!["../test_data/output/rust_project_cfg_groups.txt"]);
}

#[test]
fn rust_project_crate_attrs() {
    let (crate_graph, _proc_macros) = load_rust_project("crate-attrs.json");
    check_crate_graph(
        crate_graph,
        expect_file!["../test_data/output/rust_project_crate_attrs.txt"],
    );
}

#[test]
fn crate_graph_dedup_identical() {
    let (mut crate_graph, proc_macros) = load_cargo("regex-metadata.json");

    let (d_crate_graph, mut d_proc_macros) = (crate_graph.clone(), proc_macros.clone());

    crate_graph.extend(d_crate_graph.clone(), &mut d_proc_macros);
    assert!(crate_graph.iter().eq(d_crate_graph.iter()));
    assert_eq!(proc_macros, d_proc_macros);
}

#[test]
fn crate_graph_dedup() {
    let mut file_map = Default::default();

    let ripgrep_workspace = load_workspace_from_metadata("ripgrep-metadata.json");
    let (mut crate_graph, _proc_macros) = to_crate_graph(ripgrep_workspace, &mut file_map);
    assert_eq!(crate_graph.iter().count(), 71);

    let regex_workspace = load_workspace_from_metadata("regex-metadata.json");
    let (regex_crate_graph, mut regex_proc_macros) = to_crate_graph(regex_workspace, &mut file_map);
    assert_eq!(regex_crate_graph.iter().count(), 50);

    crate_graph.extend(regex_crate_graph, &mut regex_proc_macros);
    assert_eq!(crate_graph.iter().count(), 108);
}

#[test]
fn smoke_test_real_sysroot_cargo() {
    let file_map = &mut FxHashMap::<AbsPathBuf, FileId>::default();
    let meta: Metadata = get_test_json_file("hello-world-metadata.json");
    let manifest_path =
        ManifestPath::try_from(AbsPathBuf::try_from(meta.workspace_root.clone()).unwrap()).unwrap();
    let cargo_workspace = CargoWorkspace::new(meta, manifest_path, Default::default(), false);
    let mut sysroot = Sysroot::discover(
        AbsPath::assert(Utf8Path::new(env!("CARGO_MANIFEST_DIR"))),
        &Default::default(),
    );
    let cwd = AbsPathBuf::assert_utf8(temp_dir().join("smoke_test_real_sysroot_cargo"));
    std::fs::create_dir_all(&cwd).unwrap();
    let loaded_sysroot =
        sysroot.load_workspace(&RustSourceWorkspaceConfig::default_cargo(), false, &|_| ());
    if let Some(loaded_sysroot) = loaded_sysroot {
        sysroot.set_workspace(loaded_sysroot);
    }
    assert!(
        matches!(sysroot.workspace(), RustLibSrcWorkspace::Workspace { .. }),
        "got {}",
        sysroot.workspace()
    );
    let project_workspace = ProjectWorkspace {
        kind: ProjectWorkspaceKind::Cargo {
            cargo: cargo_workspace,
            build_scripts: WorkspaceBuildScripts::default(),
            rustc: Err(None),
            error: None,
        },
        sysroot,
        rustc_cfg: Vec::new(),
        cfg_overrides: Default::default(),
        toolchain: None,
        target: Err("target_data_layout not loaded".into()),
        extra_includes: Vec::new(),
        set_test: true,
    };
    project_workspace.to_crate_graph(
        &mut {
            |path| {
                let len = file_map.len();
                Some(*file_map.entry(path.to_path_buf()).or_insert(FileId::from_raw(len as u32)))
            }
        },
        &Default::default(),
    );
}
