//! Which game this is, and where its natives are: the same for every layer (game-adapter.md §6).

use std::path::Path;

use sixm_gta6::{BuildData, BuildId, Gta6Config, Image, Natives};
use sixm_telemetry::{Clock, SystemClock};

use crate::error::Result;
use crate::status::{ClientStatus, GameBuild, Phase};

/// Folder with build data files of a developer. Whoever sets it wants them before the embedded ones.
pub const BUILD_DATA_ENV: &str = "SIXM_BUILD_DATA";

/// A game the client works with.
pub(crate) struct Game {
    pub data: BuildData,
    /// The build, as the name of its build data file.
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "read on Linux once it joins servers")
    )]
    pub stem: String,
    pub natives: Natives,
}

/// The build of the game in `image`, which is mapped at `base`, and its natives. `None` when the
/// client refuses: the log has the reason, and `status` has it for the launcher, not yet written.
pub(crate) fn recognise(
    image: &Image,
    base: usize,
    build_data_dir: Option<&Path>,
    status: &mut ClientStatus,
) -> Result<Option<Game>> {
    let build_id = match BuildId::compute(image) {
        Ok(build_id) => build_id,
        Err(error) => {
            tracing::error!(%error, "game build identity failed");
            status.refuse_build(&error);
            return Ok(None);
        }
    };
    let stem = build_id.stem();
    tracing::info!(
        build_id = %stem,
        timestamp = build_id.timestamp,
        headers_sha256 = %build_id.headers_hex(),
        codeview_guid = %build_id.guid_hex(),
        codeview_age = build_id.age,
        "game image found"
    );
    status.game_build = Some(GameBuild {
        pe_timestamp: u64::from(build_id.timestamp),
        image_hash: build_id.image_hash(),
    });
    status.set_phase(Phase::ImageFound);
    status.write()?;

    let adapter_config = Gta6Config {
        build_data_dir: build_data_dir.map(Path::to_path_buf),
    };
    let data = match BuildData::load(&build_id, &adapter_config) {
        Ok(data) => data,
        Err(error) => {
            tracing::error!(
                build_id = %stem,
                %error,
                "game build is not supported; refusing to start"
            );
            status.refuse_build(&error);
            return Ok(None);
        }
    };
    tracing::info!(
        label = %data.label,
        natives = data.natives.len(),
        not_verified = data.unverified_natives(),
        "build data loaded"
    );

    let scan_started = SystemClock.monotonic_us();
    let bindings = match sixm_gta6::scan::scan(image, &data.scan_params()) {
        Ok(bindings) => bindings,
        Err(error) => {
            tracing::error!(%error, "native scan failed; refusing to start");
            status.refuse_build(&error);
            return Ok(None);
        }
    };
    let scan_elapsed_us = SystemClock
        .monotonic_us()
        .0
        .saturating_sub(scan_started.0)
        .max(0);
    tracing::info!(
        pdata_entries = image.pdata_entries(),
        bound = bindings.len(),
        expected = data.scan.expected_natives,
        scan_ms = scan_elapsed_us as f64 / 1000.0,
        "native scan complete"
    );
    // Whoever keeps build data is the one who compares builds.
    if let Some(dir) = build_data_dir {
        let path = dir.join(sixm_gta6::natives::dump_name(&stem));
        let dump = sixm_gta6::natives::dump(&data, &bindings, base);
        match std::fs::write(&path, dump) {
            Ok(()) => tracing::info!(path = %path.display(), "natives written"),
            Err(error) => tracing::warn!(path = %path.display(), %error, "natives not written"),
        }
    }
    let natives = match Natives::resolve(&data, &bindings) {
        Ok(natives) => {
            let missing: Vec<_> = natives.missing().collect();
            if !missing.is_empty() {
                tracing::warn!(?missing, "natives this build does not have");
            }
            natives
        }
        Err(error) => {
            tracing::error!(%error, "refusing to start");
            status.refuse_build(&error);
            return Ok(None);
        }
    };
    Ok(Some(Game {
        data,
        stem,
        natives,
    }))
}
