use std::{path::PathBuf, sync::Mutex};

use crate::{
    ipa::{IpaInfo, IpaOptions},
    device::{DeviceInfoMutex, get_provider, get_provider_from_connection, get_usbmuxd},
    error::AppError,
    operation::Operation,
    pairing::{get_sidestore_info, place_file},
};
use isideload::{
    sideload::{application::SpecialApp, sideloader::Sideloader},
    util::callbacks::{ExtensionsBehaviorCallbackBox, MaxCertsCallbackBox},
};
use tauri::{AppHandle, Manager, State, Window};

pub type SideloaderMutex =
    Mutex<Option<Sideloader<MaxCertsCallbackBox, ExtensionsBehaviorCallbackBox>>>;

/// Email of the signed-in account. Kept separate from the sideloader because
/// `SideloaderGuard` temporarily takes the sideloader out of its mutex while an
/// operation runs, which would otherwise make the app look signed out.
pub type LoggedInMutex = Mutex<Option<String>>;

pub struct SideloaderGuard<'a> {
    state: &'a SideloaderMutex,
    sideloader: Option<Sideloader<MaxCertsCallbackBox, ExtensionsBehaviorCallbackBox>>,
}

impl<'a> SideloaderGuard<'a> {
    pub fn take(state: &'a SideloaderMutex) -> Result<Self, AppError> {
        let mut guard = state.lock().unwrap();
        let sideloader = guard.take().ok_or(AppError::NotLoggedIn)?;
        Ok(Self {
            state,
            sideloader: Some(sideloader),
        })
    }

    pub fn get_mut(
        &mut self,
    ) -> &mut Sideloader<MaxCertsCallbackBox, ExtensionsBehaviorCallbackBox> {
        self.sideloader
            .as_mut()
            .expect("Sideloader should be present")
    }
}

impl Drop for SideloaderGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.state.lock().unwrap();
        *guard = self.sideloader.take();
    }
}

pub async fn sideload(
    device_state: State<'_, DeviceInfoMutex>,
    sideloader_state: State<'_, SideloaderMutex>,
    app_path: String,
) -> Result<Option<SpecialApp>, AppError> {
    let device = {
        let device_lock = device_state.lock().unwrap();
        match &*device_lock {
            Some(d) => d.clone(),
            None => return Err(AppError::NoDeviceSelected),
        }
    };

    let provider = get_provider(&device.info).await?;

    let mut sideloader = SideloaderGuard::take(&sideloader_state)?;

    let special = sideloader
        .get_mut()
        .install_app(
            &provider,
            app_path.into(),
            true,
            None::<fn(f32) -> std::future::Ready<()>>,
            Some(&device.pairing),
        )
        .await?;

    Ok(special)
}

/// Returns the bundle identifier and name of the given IPA (used to prefill the UI).
#[tauri::command]
pub async fn read_ipa_info(app_path: String) -> Result<IpaInfo, AppError> {
    tokio::task::spawn_blocking(move || crate::ipa::read_info(std::path::Path::new(&app_path)))
        .await
        .map_err(|e| AppError::Misc(e.to_string()))?
}

/// Writes a modified copy of the IPA (with `options` applied) to `dest_path`.
#[tauri::command]
pub async fn export_ipa(
    app_path: String,
    dest_path: String,
    options: IpaOptions,
) -> Result<(), AppError> {
    tokio::task::spawn_blocking(move || {
        let dest = std::path::Path::new(&dest_path);
        let res = crate::ipa::process_ipa(std::path::Path::new(&app_path), dest, &options);
        if res.is_err() {
            let _ = std::fs::remove_file(dest); // never leave a partial export
        }
        res
    })
    .await
    .map_err(|e| AppError::Misc(e.to_string()))?
}

#[tauri::command]
pub async fn sideload_operation(
    handle: AppHandle,
    window: Window,
    device_state: State<'_, DeviceInfoMutex>,
    sideloader_state: State<'_, SideloaderMutex>,
    app_path: String,
    options: Option<IpaOptions>,
) -> Result<(), AppError> {
    let op = Operation::new("sideload".to_string(), &window);
    op.start("install")?;

    // Optionally install a modified copy of the IPA.
    let mut install_path = app_path.clone();
    let mut temp_ipa: Option<PathBuf> = None;
    if let Some(options) = options {
        let temp_dir = op.fail_if_err(
            "install",
            handle
                .path()
                .temp_dir()
                .map_err(|e| AppError::Filesystem("Failed to get temp dir".into(), e.to_string())),
        )?;
        let dest = temp_dir.join(format!("iloader-custom-{}.ipa", std::process::id()));
        let (src, dst) = (app_path.clone(), dest.clone());
        let processed = tokio::task::spawn_blocking(move || {
            let info = crate::ipa::read_info(std::path::Path::new(&src))?;
            if options.is_noop_for(&info) {
                return Ok(false);
            }
            crate::ipa::process_ipa(std::path::Path::new(&src), &dst, &options).map(|_| true)
        })
        .await
        .map_err(|e| AppError::Misc(e.to_string()))
        .and_then(|r| r);
        match processed {
            Ok(true) => {
                install_path = dest.to_string_lossy().to_string();
                temp_ipa = Some(dest);
            }
            Ok(false) => {}
            Err(e) => {
                let _ = tokio::fs::remove_file(&dest).await;
                return op.fail("install", e);
            }
        }
    }

    let result = sideload(device_state, sideloader_state, install_path).await;
    if let Some(temp) = temp_ipa {
        let _ = tokio::fs::remove_file(temp).await;
    }
    op.fail_if_err("install", result)?;
    op.complete("install")?;
    Ok(())
}

#[tauri::command]
pub async fn install_sidestore_operation(
    handle: AppHandle,
    window: Window,
    device_state: State<'_, DeviceInfoMutex>,
    sideloader_state: State<'_, SideloaderMutex>,
    nightly: bool,
    live_container: bool,
) -> Result<(), AppError> {
    let op = Operation::new("install_sidestore".to_string(), &window);
    op.start("download")?;
    // TODO: Cache & check version to avoid re-downloading
    let (filename, url) = if live_container {
        if nightly {
            (
                "LiveContainerSideStore-Nightly.ipa",
                "https://github.com/LiveContainer/LiveContainer/releases/download/nightly/LiveContainer+SideStore.ipa",
            )
        } else {
            (
                "LiveContainerSideStore.ipa",
                "https://github.com/LiveContainer/LiveContainer/releases/latest/download/LiveContainer+SideStore.ipa",
            )
        }
    } else if nightly {
        (
            "SideStore-Nightly.ipa",
            "https://github.com/SideStore/SideStore/releases/download/nightly/SideStore.ipa",
        )
    } else {
        (
            "SideStore.ipa",
            "https://github.com/SideStore/SideStore/releases/latest/download/SideStore.ipa",
        )
    };

    let dest = handle
        .path()
        .temp_dir()
        .map_err(|e| AppError::Filesystem("Failed to get temp dir".into(), e.to_string()))?
        .join(filename);
    op.fail_if_err("download", download(url, &dest).await)?;
    op.move_on("download", "install")?;
    let device = {
        let device_guard = device_state.lock().unwrap();
        match &*device_guard {
            Some(d) => d.clone(),
            None => return op.fail("install", AppError::NoDeviceSelected),
        }
    };
    op.fail_if_err(
        "install",
        sideload(
            device_state,
            sideloader_state,
            dest.to_string_lossy().to_string(),
        )
        .await,
    )?;
    op.move_on("install", "pairing")?;
    let sidestore_info = op.fail_if_err(
        "pairing",
        get_sidestore_info(&device.info, live_container).await,
    )?;
    if let Some(info) = sidestore_info {
        let mut usbmuxd = op.fail_if_err("pairing", get_usbmuxd().await)?;

        let provider = op.fail_if_err(
            "pairing",
            get_provider_from_connection(&device.info, &mut usbmuxd).await,
        )?;

        op.fail_if_err(
            "pairing",
            place_file(device.pairing, &provider, info.bundle_id, info.path).await,
        )?;
    } else {
        return op.fail(
            "pairing",
            AppError::HouseArrest(
                "SideStore's not found".into(),
                "The device did not report SideStore's bundle ID as installed".into(),
            ),
        );
    }

    op.complete("pairing")?;
    Ok(())
}

/// Downloads `url` to `dest`, streaming to disk (no whole-file buffering).
///
/// If `dest` already exists and the server previously gave us an ETag, a
/// conditional request is made and the cached file is reused on `304`.
/// The file is written to a `.part` file first, so an interrupted download
/// never leaves a corrupt IPA behind.
/// Downloads with up to 3 attempts (a failed attempt never corrupts the cache).
pub async fn download(url: impl AsRef<str>, dest: &PathBuf) -> Result<(), AppError> {
    let mut last_err = None;
    for attempt in 1..=3u64 {
        match download_once(url.as_ref(), dest).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                tracing::warn!("Download attempt {attempt}/3 failed: {e}");
                last_err = Some(e);
                if attempt < 3 {
                    tokio::time::sleep(std::time::Duration::from_secs(attempt)).await;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::Download("Download failed".into())))
}

async fn download_once(url: &str, dest: &PathBuf) -> Result<(), AppError> {
    use tokio::io::AsyncWriteExt;

    let fs_err = |msg: &str, e: std::io::Error| AppError::Filesystem(msg.into(), e.to_string());

    let mut etag_path = dest.clone().into_os_string();
    etag_path.push(".etag");
    let etag_path = PathBuf::from(etag_path);
    let mut part_path = dest.clone().into_os_string();
    part_path.push(".part");
    let part_path = PathBuf::from(part_path);

    let client = reqwest::Client::new();
    let mut request = client.get(url);
    if tokio::fs::try_exists(dest).await.unwrap_or(false) {
        if let Ok(etag) = tokio::fs::read_to_string(&etag_path).await {
            let etag = etag.trim();
            if !etag.is_empty() {
                request = request.header(reqwest::header::IF_NONE_MATCH, etag);
            }
        }
    }

    let mut response = request
        .send()
        .await
        .map_err(|e| AppError::Download(e.to_string()))?;

    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        tracing::debug!("Using cached download for {}", url);
        return Ok(());
    }
    if !response.status().is_success() {
        return Err(AppError::Download(format!(
            "Failed to download file: HTTP {}",
            response.status()
        )));
    }

    let new_etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let result: Result<(), AppError> = async {
        let mut file = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| fs_err("Failed to create download file", e))?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| AppError::Download(e.to_string()))?
        {
            file.write_all(&chunk)
                .await
                .map_err(|e| fs_err("Failed to write downloaded file", e))?;
        }
        file.flush()
            .await
            .map_err(|e| fs_err("Failed to write downloaded file", e))?;
        Ok(())
    }
    .await;

    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(e);
    }

    tokio::fs::rename(&part_path, dest)
        .await
        .map_err(|e| fs_err("Failed to finalize downloaded file", e))?;

    match new_etag {
        Some(etag) => {
            let _ = tokio::fs::write(&etag_path, etag).await;
        }
        None => {
            let _ = tokio::fs::remove_file(&etag_path).await;
        }
    }

    Ok(())
}
