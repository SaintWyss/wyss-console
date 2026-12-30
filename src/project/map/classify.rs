//! What a file is for, from where it is and how it is called: its feature, its layer and its topic.
use super::{GroupKind, REST, Zone};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Folders whose folders are the features of a project.
const MODULES: &[&str] = &["modules", "modulos", "features", "domains"];
const WEB: &[&str] = &["web", "frontend", "front", "client", "mobile", "celular"];
const TESTS: &[&str] = &["test", "tests", "pruebas", "__pruebas__", "__tests__", "e2e", "ui-tests"];
const MIGRATIONS: &[&str] = &["migrations", "migraciones"];
/// Folders that help the program and are not part of it.
const ASIDE: &[&str] = &["scripts", "tools", "infra", "deploy", "ci", "examples", "landing"];
const CODE: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "rs", "py", "go", "java", "kt", "swift", "c", "cpp", "cs", "rb", "php", "vue", "svelte"];

pub(super) const SCREEN: u8 = 0;
pub(super) const ENTRY: u8 = 1;
pub(super) const APPLICATION: u8 = 2;
pub(super) const DOMAIN: u8 = 3;
pub(super) const DATA: u8 = 4;

fn layer_of(folder: &str) -> Option<u8> {
    Some(match folder {
        "http" | "entrada" | "routes" | "controllers" => ENTRY,
        "application" | "aplicacion" | "usecases" | "services" | "contract" | "contratos" | "ports" | "puertos" => APPLICATION,
        "domain" | "dominio" => DOMAIN,
        "infrastructure" | "adaptadores" | "adapters" | "persistence" => DATA,
        _ => return None,
    })
}

/// Lowercase words of a name, without accents: `EditorPedido.tsx` is `editor`, `pedido`, `tsx`.
fn words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        if low && c.is_ascii_uppercase() {
            out.push(String::new());
        }
        low = c.is_ascii_lowercase();
        for c in c.to_lowercase() {
            let c = match c { 'á' => 'a', 'é' => 'e', 'í' => 'i', 'ó' => 'o', 'ú' | 'ü' => 'u', 'ñ' => 'n', c => c };
            if c.is_ascii_alphanumeric() {
                out.last_mut().expect("never empty").push(c);
            } else {
                out.push(String::new());
            }
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn single(word: &str) -> &str {
    word.trim_end_matches('s')
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

pub(super) fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn has(folders: &[&str], names: &[&str]) -> bool {
    folders.iter().any(|f| names.contains(f))
}

pub(super) struct Placed {
    pub group: (GroupKind, String),
    /// The box it is shown in: its group, but the tests and documents of a feature go with the others.
    pub home: (GroupKind, String),
    pub layer: Option<u8>,
    pub zone: Zone,
    pub topic: String,
    /// Only ties the others together: what it imports says nothing.
    pub assembly: bool,
}

struct Features<'a> {
    names: BTreeSet<&'a str>,
    /// Folders above the ones of the features: their names are of the package.
    above: HashSet<&'a str>,
}

fn features<'a>(paths: &'a [String]) -> Features<'a> {
    let (mut names, mut above) = (BTreeSet::new(), HashSet::new());
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        for (i, part) in parts.iter().enumerate().take(parts.len().saturating_sub(2)) {
            if MODULES.contains(part) {
                above.extend(&parts[..i]);
                if !has(&parts, TESTS) {
                    names.insert(parts[i + 1]);
                }
                break;
            }
        }
    }
    Features { names, above }
}

fn feature_and_layer<'a>(path: &'a str, all: &Features<'a>) -> (Option<&'a str>, Option<u8>, bool) {
    let parts: Vec<&str> = path.split('/').collect();
    let (name, folders) = parts.split_last().expect("a path has a name");
    let inside = folders.windows(2).find(|w| MODULES.contains(&w[0]) && all.names.contains(w[1])).map(|w| w[1]);
    let lower = name.to_ascii_lowercase();
    let test = has(folders, TESTS) || lower.contains(".test.") || lower.contains(".spec.") || stem(&lower).ends_with("_test") || stem(&lower).ends_with("_tests");
    let feature = inside.or_else(|| {
        let said: Vec<String> = folders.iter().skip(1).filter(|f| !all.above.contains(*f)).copied().chain([stem(name)]).flat_map(words).collect();
        let at = |feature: &str| words(feature).first().and_then(|first| said.iter().position(|w| single(w) == single(first)));
        all.names.iter().filter_map(|f| Some((at(f)?, *f))).min_by_key(|(at, _)| *at).map(|(_, f)| f)
    });
    let layer = if lower.ends_with(".md") || matches!(folders.first(), Some(&"docs" | &"doc")) || test {
        Some(REST)
    } else if has(folders, MIGRATIONS) {
        Some(DATA)
    } else if has(folders, WEB) {
        Some(SCREEN)
    } else {
        folders.iter().rev().find_map(|f| layer_of(f)).or(inside.map(|_| ENTRY))
    };
    (feature.filter(|_| layer.is_some()), layer, inside.is_some())
}

fn shared_group(path: &str, layer: Option<u8>) -> (GroupKind, String) {
    let parts: Vec<&str> = path.split('/').collect();
    let last = parts.len() - 1;
    if layer == Some(REST) {
        let document = path.ends_with(".md") || matches!(parts[0], "docs" | "doc");
        return if document { (GroupKind::Documents, String::new()) } else { (GroupKind::Tests, String::new()) };
    }
    if last == 0 {
        return (GroupKind::Root, String::new());
    }
    if let Some(at) = parts.iter().position(|p| *p == "src").filter(|at| at + 1 < last) {
        // `src/bin/<name>/` is a program of its own.
        let to = if parts[at + 1] == "bin" && at + 2 < last { at + 2 } else { at + 1 };
        return (GroupKind::Shared, if at == 0 { parts[to].into() } else { format!("{}/{}", parts[at - 1], parts[to]) });
    }
    if matches!(parts[0], "apps" | "packages") && last > 1 {
        return (GroupKind::Shared, parts[..2].join("/"));
    }
    (GroupKind::Shared, parts[0].into())
}

fn assembly(path: &str, layer: Option<u8>, inside: bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let loose = inside && layer == Some(ENTRY) && !path.split('/').any(|f| layer_of(f) == Some(ENTRY));
    loose || name.ends_with(".module.ts") || matches!(name, "main.ts" | "main.tsx" | "main.rs" | "lib.rs" | "main.py" | "__init__.py")
}

/// Words that say what a file is, not what it is about.
const PLAIN: &[&str] = &["editor", "detalle", "controller", "module", "index", "datos", "grilla", "nuevo", "test", "spec", "rutas", "service", "repository"];

/// Topics of a feature: a word that three of its files share.
fn topics(feature: &str, files: &[(usize, &str, u8)]) -> HashMap<usize, String> {
    let own = words(feature).into_iter().next().unwrap_or_default();
    let mut layers: HashMap<String, HashSet<u8>> = HashMap::new();
    let mut count: HashMap<String, usize> = HashMap::new();
    let mut spelled: HashMap<String, BTreeMap<String, usize>> = HashMap::new();
    let mut said = Vec::new();
    for (file, path, layer) in files {
        let mut keys = Vec::new();
        for word in words(stem(path.rsplit('/').next().unwrap_or(path))) {
            if PLAIN.contains(&word.as_str()) || single(&word) == single(&own) || word.len() < 4 || word.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let key: String = single(&word).chars().take(6).collect();
            layers.entry(key.clone()).or_default().insert(*layer);
            *count.entry(key.clone()).or_default() += 1;
            *spelled.entry(key.clone()).or_default().entry(word).or_default() += 1;
            keys.push(key);
        }
        said.push((*file, keys));
    }
    said.into_iter().filter_map(|(file, keys)| {
        // The first of the best, as they are written in the name.
        let key = keys.into_iter().filter(|k| count[k] > 2).rev().max_by_key(|k| (layers[k].len(), count[k]))?;
        let word = spelled[&key].iter().max_by_key(|(word, times)| (**times, word.len()))?.0;
        Some((file, word[..1].to_uppercase() + &word[1..]))
    }).collect()
}

pub(super) fn place(paths: &[String]) -> Vec<Placed> {
    let all = features(paths);
    let mut out: Vec<Placed> = paths.iter().map(|path| {
        let (feature, layer, inside) = feature_and_layer(path, &all);
        let group = feature.map_or_else(|| shared_group(path, layer), |f| (GroupKind::Feature, f.to_owned()));
        let home = if layer == Some(REST) { shared_group(path, layer) } else { group.clone() };
        let zone = match layer {
            _ if home.0 != GroupKind::Feature => Zone::Aside,
            Some(SCREEN) => Zone::Web,
            _ => Zone::Server,
        };
        let folder: Vec<&str> = path.split('/').collect();
        let topic = if group.0 == GroupKind::Feature { String::new() } else { folder[folder.len().saturating_sub(3)..folder.len() - 1].join("/") };
        Placed { group, home, layer, zone, topic, assembly: assembly(path, layer, inside) }
    }).collect();
    // A shared group is of one side: the one of most of its files.
    let mut sides: HashMap<&(GroupKind, String), (usize, usize, usize)> = HashMap::new();
    for (path, placed) in paths.iter().zip(&out).filter(|(_, p)| p.group.0 == GroupKind::Shared) {
        let side = sides.entry(&placed.group).or_default();
        side.0 += 1;
        side.1 += usize::from(placed.layer == Some(SCREEN));
        side.2 += usize::from(CODE.contains(&extension(path)));
    }
    let sides: HashMap<(GroupKind, String), Zone> = sides.into_iter().map(|(group, (files, web, code))| {
        let top = group.1.split('/').next().unwrap_or_default();
        let zone = if ASIDE.contains(&top) || top.starts_with('.') { Zone::Aside }
            else if web * 2 > files { Zone::Web }
            else if code * 2 >= files || matches!(top, "apps" | "packages") { Zone::Server }
            else { Zone::Aside };
        (group.clone(), zone)
    }).collect();
    for placed in &mut out {
        if let Some(side) = sides.get(&placed.group) { placed.zone = *side }
    }
    for feature in &all.names {
        let files: Vec<_> = paths.iter().enumerate().filter(|(i, _)| out[*i].group.0 == GroupKind::Feature && out[*i].group.1 == *feature)
            .map(|(i, p)| (i, p.as_str(), out[i].layer.unwrap_or(REST))).collect();
        for (file, topic) in topics(feature, &files) {
            out[file].topic = topic;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_says_its_feature_its_layer_and_its_topic() {
        let paths: Vec<String> = [
            "apps/api/src/modules/ventas/http/pedidos.controller.ts",
            "apps/api/src/modules/ventas/application/pedidos.ts",
            "apps/api/src/modules/ventas/domain/pedidos.ts",
            "apps/api/src/modules/ventas/infrastructure/precios.pg.ts",
            "apps/api/src/modules/ventas/ventas.module.ts",
            "apps/api/migrations/0001_ventas.sql",
            "apps/web/src/modulos/ventas/EditorPedido.tsx",
            "apps/web/src/componentes/Boton.tsx",
            "apps/api/test/ventas.test.ts",
            "apps/api/src/common/reloj.ts",
            "docs/inicio.md",
            "package.json",
            "scripts/copia.py",
        ].map(String::from).to_vec();
        let placed = place(&paths);
        let seen: Vec<_> = placed.iter().map(|p| (p.group.1.as_str(), p.layer, p.zone, p.topic.as_str(), p.assembly)).collect();
        assert_eq!(seen[0], ("ventas", Some(ENTRY), Zone::Server, "Pedidos", false));
        assert_eq!(seen[1], ("ventas", Some(APPLICATION), Zone::Server, "Pedidos", false));
        assert_eq!(seen[2].1, Some(DOMAIN));
        assert_eq!(seen[3], ("ventas", Some(DATA), Zone::Server, "", false));
        assert!(seen[4].4);
        assert_eq!((seen[5].0, seen[5].1), ("ventas", Some(DATA)));
        assert_eq!(seen[6], ("ventas", Some(SCREEN), Zone::Web, "Pedidos", false));
        assert_eq!((seen[7].0, seen[7].2), ("web/componentes", Zone::Web));
        assert_eq!((seen[8].0, seen[8].1, seen[8].2), ("ventas", Some(REST), Zone::Aside));
        assert_eq!((seen[9].0, seen[9].2), ("api/common", Zone::Server));
        assert_eq!(placed[10].group.0, GroupKind::Documents);
        assert_eq!(placed[11].group.0, GroupKind::Root);
        assert_eq!(seen[12].2, Zone::Aside);
    }

    #[test]
    fn a_program_without_features_is_split_by_its_folders() {
        let paths: Vec<String> = ["src/host/core.rs", "src/bin/consola/main.rs", "src/lib.rs", "src/host/core_tests.rs"].map(String::from).to_vec();
        let placed = place(&paths);
        assert_eq!(placed[0].group.1, "host");
        assert_eq!(placed[1].group.1, "consola");
        assert_eq!((placed[2].group.1.as_str(), placed[2].zone), ("src", Zone::Server));
        assert_eq!(placed[3].layer, Some(REST));
    }
}
