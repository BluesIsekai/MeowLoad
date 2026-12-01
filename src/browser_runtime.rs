use crate::bin_manager;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;

const UV_VERSION: &str = "0.13.10";
const CAMOUFOX_VERSION: &str = "0.5.9";

fn command(program: &Path, root: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .creation_flags(0x08000000)
        .env("WIN_PD_OVERRIDE_LOCAL_APPDATA", root.join("cache"))
        .env("UV_CACHE_DIR", root.join("uv-cache"))
        .env("UV_PYTHON_INSTALL_DIR", root.join("python"))
        .env_remove("CAMOUFOX_EXECUTABLE_PATH");
    command
}

async fn setup_step(
    mut command: Command,
    description: &str,
    timeout: Duration,
) -> Result<(), String> {
    let output = tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| format!("{description} timed out. Try browser inspection again."))?
        .map_err(|error| format!("{description} failed. {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = stderr
        .lines()
        .chain(stdout.lines().rev())
        .find(|line| !line.trim().is_empty())
        .unwrap_or("No error details were reported.");
    Err(format!("{description} failed. {detail}"))
}

pub async fn capture_command(status: &impl Fn(String)) -> Result<Command, String> {
    let root = dirs::data_local_dir()
        .ok_or("Could not locate local application data for Camoufox.")?
        .join("Meowload")
        .join("browser-runtime")
        .join(format!("camoufox-{CAMOUFOX_VERSION}"));
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let python = root.join("env/Scripts/python.exe");
    let ready = root.join("installed");
    if ready.is_file() && python.is_file() {
        return Ok(command(&python, &root));
    }

    status("Preparing Camoufox for first use…".into());
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("setup.lock"))
        .map_err(|error| error.to_string())?;
    let _lock = tokio::task::spawn_blocking(move || {
        lock.lock()?;
        Ok::<_, std::io::Error>(lock)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    if ready.is_file() && python.is_file() {
        return Ok(command(&python, &root));
    }

    let uv = root.join("uv.exe");
    if !uv.is_file() {
        let asset = format!("uv-{UV_VERSION}-x86_64-pc-windows-msvc.zip");
        let url = format!(
            "https://releases.astral.sh/github/uv/releases/download/{UV_VERSION}/uv-x86_64-pc-windows-msvc.zip"
        );
        let archive = tokio::time::timeout(
            Duration::from_secs(180),
            bin_manager::download_file(&|_| {}, &url, &asset),
        )
        .await
        .map_err(|_| "Browser setup download timed out.")??;
        let mut archive = zip::ZipArchive::new(File::open(archive).map_err(|e| e.to_string())?)
            .map_err(|error| error.to_string())?;
        let mut executable = archive
            .by_name("uv.exe")
            .map_err(|error| error.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(&root).map_err(|e| e.to_string())?;
        std::io::copy(&mut executable, &mut file).map_err(|error| error.to_string())?;
        file.persist(&uv).map_err(|error| error.to_string())?;
    }

    status("Setting up Camoufox’s private Python runtime…".into());
    let mut environment = command(&uv, &root);
    environment
        .args([
            "--no-config",
            "venv",
            "--managed-python",
            "--python",
            "3.13",
            "--allow-existing",
        ])
        .arg(root.join("env"));
    let dependency_timeout = Duration::from_secs(600);
    setup_step(environment, "Python setup", dependency_timeout).await?;

    let mut install = command(&uv, &root);
    install
        .args(["--no-config", "pip", "install", "--python"])
        .arg(&python)
        .args([
            &format!("camoufox=={CAMOUFOX_VERSION}"),
            "platformdirs==4.14.9",
        ]);
    setup_step(install, "Camoufox package setup", dependency_timeout).await?;

    status("Downloading Camoufox with uBlock Origin. The browser download is about 1.3 GB.".into());
    let mut fetch = command(&python, &root);
    fetch.args(["-I", "-m", "camoufox", "fetch"]);
    setup_step(
        fetch,
        "Camoufox browser download",
        Duration::from_secs(3600),
    )
    .await?;
    fs::write(ready, []).map_err(|error| error.to_string())?;
    Ok(command(&python, &root))
}
