include!("store_shared.rs");
include!("launch_update.rs");
impl Desktop {
    pub(super) async fn catalog_action(&self, app: &AppHandle, cmd: &str, a: &Value) -> Reply {
        match cmd {
            "check_for_updates" => {
                let settings = self.core.settings().map_err(err)?;
                let result = updater::check_updates(
                    settings.preview_updates,
                    &updater::default_update_cache_path(),
                )
                .await;
                let release = result.release.filter(|r| {
                    a["manual"] == true || r.version.to_string() != settings.skip_version
                });
                let dto=release.as_ref().map(|r|json!({"version":r.version.to_string(),"tag":r.tag,"preview":r.preview,
                    "url":r.page,"installerUrl":r.url,"sha256":r.sha256,"notes":"","size":0,"publishedAt":""}));
                if matches!(
                    result.status,
                    updater::CheckStatus::Available | updater::CheckStatus::UpToDate
                ) {
                    let previous = std::mem::replace(
                        &mut self.catalog.lock().unwrap().release,
                        release.clone(),
                    );
                    if let Some(found) = release.filter(|r| {
                        a["manual"] != true
                            && previous.as_ref().map(|p| p.version) != Some(r.version)
                    }) {
                        use windrop_win_shell::{contract::ToastPayload, toast::show_toast};
                        let _ = show_toast(&ToastPayload::Update {
                            version: found.version.to_string(),
                            preview: found.preview,
                            title_text: L::f("update.title", &[&found.version]),
                            body_text: L::t(if found.preview {
                                "update.bodyPreview"
                            } else {
                                "update.body"
                            }),
                            now_label: L::t("update.now"),
                            later_label: L::t("update.later"),
                        });
                    }
                    self.publish(app)?;
                }
                Ok(
                    json!({"available":dto.is_some(),"release":dto,"current":app.package_info().version.to_string(),"error":result.detail}),
                )
            }
            "download_and_install_update" => {
                let release = self
                    .catalog
                    .lock()
                    .unwrap()
                    .release
                    .clone()
                    .filter(|r| a["release"]["sha256"] == r.sha256 && a["release"]["tag"] == r.tag)
                    .ok_or("check for updates before installing")?;
                let settings = self.core.settings().map_err(err)?;
                let folder = self.core.paths().settings.with_file_name("updates");
                let path = updater::download_verified_installer(
                    &release,
                    &settings.update_source,
                    &folder,
                    None,
                )
                .await?;
                if !updater::verify_file_sha256(&path, &release.sha256).map_err(err)? {
                    return Err("installer verification failed".into());
                }
                launch_update(
                    &path,
                    settings.delete_installer_after_install,
                    settings.update_launch == "window",
                )?;
                Ok(Value::Null)
            }
            _ => {
                let result=self.store_action(cmd,a).await?;
                if !matches!(cmd,"fetch_store_catalog"|"set_plugin_permission") { self.publish(app)?; }
                Ok(result)
            }
        }
    }
}
