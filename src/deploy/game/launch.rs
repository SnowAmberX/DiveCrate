use super::{process, summary::same_contents, *};
use std::process::{Command, Stdio};

const MANUAL: &str = "STEAM_UNAVAILABLE 无法确认本机 Steam 会启动这个游戏目录。请打开 Steam 手动启动《绝地潜兵 2》。";

pub(crate) fn launch(store: &mut Store) -> Result<()> {
    verify_and_launch(store, &mut process::require_closed, &mut |root| {
        let client = Client::resolve(&root)?;
        Ok(move || client.start(root))
    })
}

pub(super) fn verify_and_launch<F>(
    store: &mut Store,
    guard: &mut dyn FnMut() -> Result<()>,
    prepare: &mut dyn FnMut(PathBuf) -> Result<F>,
) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    ensure!(
        !crate::settings::game_write_pending(store)?,
        "SETTINGS_RECOVERY_REQUIRED 请先在 MOD 设置页核对中断的保存"
    );
    let target = Game::open(store)?;
    let record = target.load(store)?;
    ensure!(
        record.pending.is_none(),
        "RECOVERY_REQUIRED 请先处理上次中断的部署"
    );
    let _lock = record
        .layout
        .as_ref()
        .map(|_| target.lock(&record))
        .transpose()?;
    target.verify(store, &record)?;
    guard()?;
    let planned = plan::compute(store)?;
    ensure!(
        !planned
            .findings
            .iter()
            .any(|finding| finding.level == "blocker" && finding.code != "EMPTY_SELECTION"),
        "BLOCKED 请处理当前预设的兼容性问题"
    );
    let owned = record.active.as_ref().map(|receipt| &receipt.files);
    ensure!(
        owned.map_or(0, BTreeMap::len) == planned.actions.len()
            && planned.actions.iter().all(|next| {
                owned
                    .and_then(|files| files.get(&next.output))
                    .is_some_and(|item| {
                        same_contents(next, item)
                            && next.build_id == item.wanted.build
                            && next.source == item.wanted.path_in_build
                    })
            })
            && (planned.actions.is_empty()
                || record
                    .active
                    .as_ref()
                    .and_then(|receipt| receipt.profile.as_ref())
                    .is_some_and(|profile| profile.id == planned.profile_id)),
        "DEPLOYMENT_DIFFERS 当前预设和游戏部署不同，请先预览部署或清除"
    );
    let start = prepare(target.root().to_owned())?;
    backend::inspect_steady(
        store,
        &target,
        record.layout.is_some(),
        owned,
        &BTreeMap::new(),
    )?;
    // Even a patch for a different archive could change what the game loads.
    for entry in fs::read_dir(target.data())? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("FOREIGN_TARGET 游戏数据中存在无法识别的文件名"))?;
        if !owned.is_some_and(|files| files.contains_key(&name))
            && name.to_ascii_lowercase().contains(".patch_")
        {
            anyhow::bail!(
                "FOREIGN_TARGET 游戏目录还有其他工具部署的文件 {name}。请先在原管理器清除或到 Steam 手动启动。"
            );
        }
    }
    target.verify(store, &record)?;
    guard()?;
    start()
}

struct Client {
    steam_root: PathBuf,
    executable: PathBuf,
    identity: Key,
    file: File,
}

impl Client {
    fn resolve(target: &Path) -> Result<Self> {
        let mut clients = Vec::new();
        for root in steam::local_clients() {
            let Some(root) = fsx::local_existing(&root, true) else {
                continue;
            };
            if clients.contains(&root) {
                continue;
            }
            if steam::verify_client_target(&root, target).unwrap_or(false) {
                clients.push(root);
            }
        }
        ensure!(clients.len() == 1, "{MANUAL}");
        let steam_root = clients.pop().context(MANUAL)?;
        let (executable, file) = client_executable(&steam_root).context(MANUAL)?;
        let identity = fsx::file_id(&file)?.into();
        Ok(Self {
            steam_root,
            executable,
            identity,
            file,
        })
    }

    fn start(self, target: PathBuf) -> Result<()> {
        ensure!(
            steam::verify_client_target(&self.steam_root, &target).unwrap_or(false)
                && fsx::local_existing(&self.executable, false).as_ref() == Some(&self.executable)
                && backend::file_key(&self.executable)? == self.identity
                && Key::from(fsx::file_id(&self.file)?) == self.identity,
            "{MANUAL}"
        );
        process::require_closed()?;
        // The command contains no path, URL, or arguments from the profile or game data.
        Command::new(&self.executable)
            .args(["-applaunch", steam::APP_ID])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context(MANUAL)?;
        Ok(())
    }
}

#[cfg(windows)]
fn client_executable(root: &Path) -> Result<(PathBuf, File)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

    let path = fsx::local_existing(&root.join("steam.exe"), false).context(MANUAL)?;
    // Hold the verified file open without write or delete sharing until Steam spawns.
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && !fsx::link(&meta) && fsx::file_id(&file)?.links == 1,
        "{MANUAL}"
    );
    ensure!(trusted_publisher(&path, &file), "{MANUAL}");
    Ok((path, file))
}

#[cfg(windows)]
fn trusted_publisher(path: &Path, file: &File) -> bool {
    use std::{
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
        ptr::null_mut,
    };
    use windows_sys::Win32::Security::{
        Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW},
        WinTrust::*,
    };
    let path = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: the file, terminated path, tagged union and trust state are valid for
    // this block. Certificates returned by the provider are used before it closes.
    unsafe {
        let verified = WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        ) == 0;
        let publisher = if verified {
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            let signer =
                (!provider.is_null()).then(|| WTHelperGetProvSignerFromChain(provider, 0, 0, 0));
            let cert = signer
                .filter(|p| !p.is_null())
                .and_then(|p| WTHelperGetProvCertFromChain(p, 0).as_ref())
                .map(|cert| cert.pCert)
                .filter(|p| !p.is_null());
            cert.is_some_and(|cert| {
                let mut name = [0u16; 128];
                let len = CertGetNameStringW(
                    cert,
                    CERT_NAME_SIMPLE_DISPLAY_TYPE,
                    0,
                    std::ptr::null(),
                    name.as_mut_ptr(),
                    name.len() as u32,
                );
                let valid = name
                    .get(..len as usize)
                    .and_then(|s| s.strip_suffix(&[0]))
                    .and_then(|s| String::from_utf16(s).ok());
                matches!(valid.as_deref(), Some("Valve Corp." | "Valve Corporation"))
            })
        } else {
            false
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        );
        publisher
    }
}
