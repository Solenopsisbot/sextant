//! Durable landmark observations. A region holds 32 by 32 chunks.
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::Position;

pub(super) type Blocks = HashMap<Position, Arc<str>>;
type Changes = HashMap<Position, Option<Arc<str>>>;
type Region = (i32, i32);
type Groups = BTreeMap<Arc<str>, Vec<Position>>;

fn region(pos: Position) -> Region {
    (pos.x.div_euclid(512), pos.z.div_euclid(512))
}

fn read(path: &Path) -> io::Result<Groups> {
    match File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(BufReader::new(file))?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Groups::default()),
        Err(err) => Err(err),
    }
}

fn load(root: &Path, skip_damaged: bool) -> io::Result<Blocks> {
    let files = match fs::read_dir(root) {
        Ok(files) => files,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Blocks::default()),
        Err(err) => return Err(err),
    };
    let mut blocks = Blocks::new();
    for entry in files {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        match read(&path) {
            Ok(groups) => {
                for (id, positions) in groups {
                    blocks.extend(positions.into_iter().map(|pos| (pos, id.clone())));
                }
            }
            Err(err) if skip_damaged => {
                eprintln!("Sextant: reading landmark region {}: {err}", path.display())
            }
            Err(err) => return Err(err),
        }
    }
    Ok(blocks)
}

fn write_region(root: &Path, (x, z): Region, updates: &Changes) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let path = root.join(format!("r.{x}.{z}.json"));
    // The stable lock name survives atomic replacement. Merge observations from
    // concurrent instances before publishing. Readers see the old or new region.
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut groups = read(&path)?;
    for positions in groups.values_mut() {
        positions.retain(|pos| !updates.contains_key(pos));
    }
    for (&pos, id) in updates {
        if let Some(id) = id {
            groups.entry(id.clone()).or_default().push(pos);
        }
    }
    groups.retain(|_, positions| !positions.is_empty());
    let temp = path.with_extension("tmp");
    let mut output = BufWriter::new(File::create(&temp)?);
    serde_json::to_writer(&mut output, &groups)?;
    output.flush()?;
    output.get_ref().sync_all()?;
    drop(output);
    fs::rename(temp, path)
}

fn save(root: &Path, updates: Changes) -> Changes {
    let mut regions = BTreeMap::<Region, Changes>::new();
    for (pos, id) in updates {
        regions.entry(region(pos)).or_default().insert(pos, id);
    }
    let mut retry = Changes::new();
    for (region, updates) in regions {
        if let Err(err) = write_region(root, region, &updates) {
            eprintln!(
                "Sextant: saving landmark region {region:?} in {}: {err}",
                root.display()
            );
            retry.extend(updates);
        }
    }
    retry
}

pub(super) struct Store {
    root: PathBuf,
    dirty: Changes,
    writer: Option<JoinHandle<Changes>>,
    next_save: Instant,
}

impl Store {
    pub(super) fn open(root: PathBuf) -> (Self, Blocks) {
        let blocks = load(&root, true).unwrap_or_else(|err| {
            eprintln!("Sextant: reading landmark cache {}: {err}", root.display());
            Blocks::default()
        });
        (
            Self {
                root,
                dirty: Changes::new(),
                writer: None,
                next_save: Instant::now(),
            },
            blocks,
        )
    }

    pub(super) fn changed(&mut self, pos: Position, id: Option<Arc<str>>) {
        self.dirty.insert(pos, id);
    }

    fn collect_writer(&mut self) {
        if let Some(writer) = self.writer.take() {
            for (pos, old) in writer.join().expect("landmark writer panicked") {
                // A more recent change to the same coordinate wins over a retry.
                self.dirty.entry(pos).or_insert(old);
            }
        }
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.collect_writer();
        self.dirty = save(&self.root, std::mem::take(&mut self.dirty));
        if self.dirty.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other("landmark region write failed"))
        }
    }

    pub(super) fn reload(&mut self) -> io::Result<Blocks> {
        self.flush()?;
        load(&self.root, false)
    }

    pub(super) fn tick(&mut self) {
        if self.writer.as_ref().is_some_and(|w| !w.is_finished()) {
            return;
        }
        self.collect_writer();
        if !self.dirty.is_empty() && Instant::now() >= self.next_save {
            let root = self.root.clone();
            let updates = std::mem::take(&mut self.dirty);
            self.writer = Some(thread::spawn(move || save(&root, updates)));
            self.next_save = Instant::now() + Duration::from_secs(2);
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_sessions_merge_edits_and_removals_across_region_boundaries() {
        let root = std::env::temp_dir().join(format!(
            "sextant-regions-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        let pos = |x| Position { x, y: 0, z: 0 };
        let (mut a, _) = Store::open(root.clone());
        let (mut b, _) = Store::open(root.clone());
        a.changed(pos(-1), Some("minecraft:chest".into()));
        a.changed(pos(0), Some("minecraft:beacon".into()));
        b.changed(pos(1), Some("minecraft:furnace".into()));
        a.tick();
        b.tick();
        drop(a);
        drop(b);
        let (mut c, blocks) = Store::open(root.clone());
        assert_eq!(blocks.len(), 3);
        c.changed(pos(-1), None);
        c.changed(pos(0), Some("minecraft:hopper".into()));
        drop(c);
        assert_eq!(
            load(&root, false).unwrap(),
            Blocks::from([
                (pos(0), "minecraft:hopper".into()),
                (pos(1), "minecraft:furnace".into())
            ])
        );
        fs::remove_dir_all(root).unwrap();
    }
}
