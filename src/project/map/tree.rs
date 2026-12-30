//! The folders of a map. A folder with only another one inside goes in the same row.
use super::Map;

#[derive(Debug, Default)]
pub struct Folder {
    pub name: String,
    /// Ends in `/`; empty for the project.
    pub path: String,
    pub folders: Vec<Folder>,
    pub files: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Folder { path: String, name: String, depth: usize },
    File { file: usize, depth: usize },
}

impl Folder {
    pub fn new(map: &Map) -> Self {
        let mut root = Self::default();
        for (i, file) in map.files.iter().enumerate() {
            let mut at = &mut root;
            let mut folders: Vec<&str> = file.path.split('/').collect();
            folders.pop();
            for name in folders {
                // The files are in order: a folder is always the last one or a new one.
                if at.folders.last().is_none_or(|f| f.name != name) && !at.folders.iter().any(|f| f.name == name) {
                    at.folders.push(Self { name: name.into(), path: format!("{}{name}/", at.path), ..Default::default() });
                }
                at = at.folders.iter_mut().rev().find(|f| f.name == name).expect("just added");
            }
            at.files.push(i);
        }
        root.settle(map);
        root
    }

    fn settle(&mut self, map: &Map) {
        for folder in &mut self.folders {
            while folder.files.is_empty() && folder.folders.len() == 1 {
                let mut only = folder.folders.pop().expect("it has one");
                only.name = format!("{}/{}", folder.name, only.name);
                *folder = only;
            }
            folder.settle(map);
        }
        self.folders.sort_by_cached_key(|f| f.name.to_lowercase());
        self.files.sort_by_cached_key(|f| map.files[*f].name().to_lowercase());
    }

    /// The rows to show when `open` says which folders are.
    pub fn rows(&self, open: &dyn Fn(&str) -> bool) -> Vec<Row> {
        let mut out = Vec::new();
        self.fill(0, open, &mut out);
        out
    }

    fn fill(&self, depth: usize, open: &dyn Fn(&str) -> bool, out: &mut Vec<Row>) {
        for folder in &self.folders {
            out.push(Row::Folder { path: folder.path.clone(), name: folder.name.clone(), depth });
            if open(&folder.path) { folder.fill(depth + 1, open, out) }
        }
        out.extend(self.files.iter().map(|file| Row::File { file: *file, depth }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_in_the_tree_once() {
        let map = super::super::tests::shop();
        let tree = Folder::new(&map);
        let rows = tree.rows(&|_| true);
        let mut files: Vec<usize> = rows.iter().filter_map(|r| if let Row::File { file, .. } = r { Some(*file) } else { None }).collect();
        files.sort_unstable();
        assert_eq!(files, (0..map.files.len()).collect::<Vec<_>>());
        for row in &rows {
            if let Row::Folder { path, .. } = row { assert!(!map.inside(path).is_empty(), "{path}") }
        }
        let closed: Vec<_> = tree.rows(&|_| false).into_iter().map(|r| match r { Row::Folder { name, .. } => name, Row::File { file, .. } => map.files[file].path.clone() }).collect();
        assert_eq!(closed, ["apps", "docs", "package.json"]);
        assert!(rows.iter().any(|r| matches!(r, Row::Folder { name, .. } if name == "modulos")));
    }
}
