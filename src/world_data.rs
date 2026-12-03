//! Locations for Sextant data belonging to a known save or remote account.
use std::path::{Path, PathBuf};

use mod_api::{ClientHost, PlayerRef, ServerHost};
use sha1::{Digest, Sha1};

pub(super) fn digest(key: &str) -> String {
    format!("{:x}", Sha1::digest(key.as_bytes()))
}

pub(super) fn client_root(host: &dyn ClientHost, player: PlayerRef, kind: &str) -> Option<PathBuf> {
    let session = host.client_session().client_server()?;
    if session.integrated_local {
        let folder = Path::new(session.save_folder?);
        if folder.file_name().map(Path::new) != Some(folder) {
            return None;
        }
        Some(
            host.instance_dir()
                .join("saves")
                .join(folder)
                .join("sunrise-mod-data/sextant")
                .join(kind),
        )
    } else {
        let address = session.address?;
        // A redacted invitation cannot identify the save behind it.
        if address.is_empty() || address.starts_with("Friend's world") {
            return None;
        }
        Some(
            host.instance_dir()
                .join("sunrise-mod-data/sextant")
                .join(kind)
                .join("servers")
                .join(digest(address))
                .join(player.uuid().to_string()),
        )
    }
}

pub(super) fn server_root(host: &dyn ServerHost, kind: &str) -> Option<PathBuf> {
    Some(
        host.world_dir()?
            .join("sunrise-mod-data/sextant")
            .join(kind),
    )
}
