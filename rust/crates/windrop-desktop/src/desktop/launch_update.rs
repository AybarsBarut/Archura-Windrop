/// Start the verified installer just like the WPF updater. The installer
/// closes the desktop, so a separate unelevated helper waits for success.
fn launch_update(path: &Path, delete_after: bool, show: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if delete_after {
        let helper = path.with_file_name(format!("windrop-cleanup-{}.ps1", uuid::Uuid::new_v4()));
        let start = || -> std::io::Result<()> {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&helper)?;
            file.write_all(updater::CLEANUP_SCRIPT_PS1.as_bytes())?;
            drop(file);
            let system = std::env::var_os("SystemRoot")
                .ok_or_else(|| std::io::Error::other("no Windows directory"))?;
            let powershell =
                Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            std::process::Command::new(powershell)
                .args(updater::build_cleanup_powershell_args(&helper, path, show))
                .creation_flags(0x08000000)
                .spawn()?;
            Ok(())
        };
        if start().is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(helper);
    }
    let mut args = vec!["/SILENT".to_owned(), "/NORESTART".to_owned()];
    if show {
        args.push("/SHOWAPP".to_owned());
    }
    uac::run_elevated(path, &args, false, false).map_err(err)?;
    Ok(())
}
