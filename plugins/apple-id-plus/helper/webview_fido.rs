// SPDX-License-Identifier: GPL-2.0-only
//! WebView2 WebAuthn ceremony for the isolated Apple ID Plus helper.
//! The page is served by Apple's gsa.apple.com origin; the user click gives
//! WebAuthn its transient user activation. PIN/touch stay in Windows Security.
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::EventLoopBuilderExtWindows;
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

pub fn run_webview_ceremony(challenge_json: String) -> Result<String, &'static str> {
    let challenge = serde_json::to_string(&challenge_json).map_err(|_| "webview-encode")?;
    let script = r#"
(function() {
  const CHALLENGE_JSON = __CHALLENGE__;
  function b64ToBytes(s) {
    s = s.replace(/-/g, '+').replace(/_/g, '/');
    while (s.length % 4) s += '=';
    const bin = atob(s);
    return Uint8Array.from(bin, c => c.charCodeAt(0));
  }
  function bufToB64(buf) {
    const bytes = new Uint8Array(buf);
    let binary = '';
    for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
    return btoa(binary);
  }
  const REQUESTED_LANG = __LANG__;
  const TEXTS = {
    en: {
      title: "Security key verification",
      desc: "Click the button below, then follow the Windows prompt to touch your security key or enter its PIN. Verification data is sent only to Apple.",
      useKey: "Use security key",
      footer: "After Apple ID sign-in, windrop goes on to request AirDrop credentials",
      waiting: "Waiting for Windows…",
      prompt: "Finish the touch or PIN step in the Windows security key window",
      verified: "Verified",
      continuing: "Verified. Continuing Apple ID sign-in…",
      cancelled: "Verification cancelled. Click the button to try again.",
      failed: "Security key verification failed. Try again.",
      retry: "Retry security key"
    },
    zh: {
      title: "安全密钥验证",
      desc: "请点击下方按钮，然后按 Windows 提示触摸安全密钥或输入 PIN。验证信息只发送给 Apple。",
      useKey: "使用安全密钥验证",
      footer: "Apple ID 登录完成后，windrop 会继续申请 AirDrop 凭据",
      waiting: "等待 Windows 验证…",
      prompt: "请在 Windows 安全密钥窗口中完成触摸或 PIN",
      verified: "验证完成",
      continuing: "验证完成，正在继续 Apple ID 登录…",
      cancelled: "已取消验证，可点击按钮重试。",
      failed: "安全密钥验证失败，请重试。",
      retry: "重试安全密钥验证"
    },
    "zh-Hant": {
      title: "安全密鑰驗證",
      desc: "請點擊下方按鈕，然後依照 Windows 提示觸碰安全密鑰或輸入 PIN。驗證資訊只會傳送給 Apple。",
      useKey: "使用安全密鑰驗證",
      footer: "Apple ID 登入完成後，windrop 會繼續申請 AirDrop 憑證",
      waiting: "等候 Windows 驗證…",
      prompt: "請在 Windows 安全密鑰視窗中完成觸碰或 PIN",
      verified: "驗證完成",
      continuing: "驗證完成，正在繼續 Apple ID 登入…",
      cancelled: "已取消驗證，可點擊按鈕重試。",
      failed: "安全密鑰驗證失敗，請重試。",
      retry: "重試安全密鑰驗證"
    },
    fr: {
      title: "Vérification de la clé de sécurité",
      desc: "Cliquez sur le bouton ci-dessous, puis suivez les instructions de Windows pour toucher votre clé de sécurité ou saisir son code PIN. Les données de vérification sont envoyées uniquement à Apple.",
      useKey: "Utiliser la clé de sécurité",
      footer: "Une fois la connexion à l’identifiant Apple terminée, windrop demandera les identifiants AirDrop.",
      waiting: "En attente de Windows…",
      prompt: "Touchez la clé ou saisissez le code PIN dans la fenêtre Windows.",
      verified: "Vérification effectuée",
      continuing: "Vérification effectuée. Poursuite de la connexion à l’identifiant Apple…",
      cancelled: "Vérification annulée. Cliquez sur le bouton pour réessayer.",
      failed: "Échec de la vérification de la clé de sécurité. Réessayez.",
      retry: "Réessayer la vérification"
    },
    es: {
      title: "Verificación de la clave de seguridad",
      desc: "Haz clic en el botón de abajo y sigue las indicaciones de Windows para tocar la clave de seguridad o escribir su PIN. Los datos de verificación solo se envían a Apple.",
      useKey: "Usar la clave de seguridad",
      footer: "Cuando termine el inicio de sesión con el ID de Apple, windrop solicitará la credencial de AirDrop.",
      waiting: "Esperando a Windows…",
      prompt: "Completa el toque o el PIN en la ventana de la clave de seguridad de Windows.",
      verified: "Verificación completada",
      continuing: "Verificación completada. Continuando con el inicio de sesión de Apple ID…",
      cancelled: "Verificación cancelada. Haz clic en el botón para volver a intentarlo.",
      failed: "No se pudo verificar la clave de seguridad. Inténtalo de nuevo.",
      retry: "Reintentar la verificación de la clave de seguridad"
    },
    ko: {
      title: "보안 키 인증",
      desc: "아래 버튼을 클릭한 다음 Windows 안내에 따라 보안 키를 터치하거나 PIN을 입력하세요. 인증 정보는 Apple에만 전송됩니다.",
      useKey: "보안 키로 인증",
      footer: "Apple ID 로그인이 완료되면 windrop이 AirDrop 자격 증명을 계속 요청합니다",
      waiting: "Windows 인증 대기 중…",
      prompt: "Windows 보안 키 창에서 터치 또는 PIN을 완료하세요",
      verified: "인증 완료",
      continuing: "인증 완료. Apple ID 로그인을 계속하는 중…",
      cancelled: "인증이 취소되었습니다. 버튼을 클릭하여 다시 시도하세요.",
      failed: "보안 키 인증에 실패했습니다. 다시 시도하세요.",
      retry: "보안 키 인증 다시 시도"
    },
    ja: {
      title: "セキュリティキーの確認",
      desc: "下のボタンをクリックし、Windows の案内に従ってセキュリティキーをタッチするか PIN を入力してください。確認情報は Apple にのみ送信されます。",
      useKey: "セキュリティキーで確認",
      footer: "Apple ID のサインインが完了すると、windrop が引き続き AirDrop 認証情報を要求します",
      waiting: "Windows の確認を待っています…",
      prompt: "Windows のセキュリティキー ウィンドウでタッチまたは PIN を完了してください",
      verified: "確認完了",
      continuing: "確認完了。Apple ID のサインインを続行しています…",
      cancelled: "確認がキャンセルされました。ボタンをクリックして再試行してください。",
      failed: "セキュリティキーの確認に失敗しました。もう一度お試しください。",
      retry: "セキュリティキーの確認を再試行"
    },
    ru: {
      title: "Проверка ключа безопасности",
      desc: "Нажмите кнопку ниже, затем следуйте подсказкам Windows, чтобы коснуться ключа безопасности или ввести PIN-код. Данные проверки отправляются только Apple.",
      useKey: "Использовать ключ безопасности",
      footer: "После завершения входа в Apple ID windrop продолжит запрашивать данные AirDrop.",
      waiting: "Ожидание Windows…",
      prompt: "Завершите касание или ввод PIN-кода в окне ключа безопасности Windows.",
      verified: "Проверка завершена",
      continuing: "Проверка завершена. Продолжение входа в Apple ID…",
      cancelled: "Проверка отменена. Нажмите кнопку, чтобы повторить попытку.",
      failed: "Не удалось проверить ключ безопасности. Повторите попытку.",
      retry: "Повторить проверку ключа безопасности"
    },
    uk: {
      title: "Перевірка ключа безпеки",
      desc: "Натисніть кнопку нижче, а потім дотримуйтесь підказок Windows, щоб торкнутися ключа безпеки або ввести PIN-код. Дані перевірки надсилаються лише Apple.",
      useKey: "Використати ключ безпеки",
      footer: "Після завершення входу в Apple ID windrop продовжить запитувати дані AirDrop.",
      waiting: "Очікування Windows…",
      prompt: "Завершіть дотик або введення PIN-коду у вікні ключа безпеки Windows.",
      verified: "Перевірку завершено",
      continuing: "Перевірку завершено. Продовження входу в Apple ID…",
      cancelled: "Перевірку скасовано. Натисніть кнопку, щоб спробувати ще раз.",
      failed: "Не вдалося перевірити ключ безпеки. Спробуйте ще раз.",
      retry: "Повторити перевірку ключа безпеки"
    }
  };
  function selectedLanguage() {
    let tag = String(REQUESTED_LANG || '').toLowerCase().replace(/_/g, '-');
    if (!tag || tag === 'auto') tag = (navigator.language || '').toLowerCase().replace(/_/g, '-');
    if (tag.startsWith('zh')) return /(hant|tw|hk|mo)/.test(tag) ? 'zh-Hant' : 'zh';
    const primary = tag.split('-')[0];
    return TEXTS[primary] ? primary : 'en';
  }
  const ACTIVE_TEXT = TEXTS[selectedLanguage()] || TEXTS.en;
  const T = key => ACTIVE_TEXT[key] || TEXTS.en[key] || key;
  const css = `
    :root {
      color-scheme: light dark;
      --nd-bg: #f4f5f7;
      --nd-card: #ffffff;
      --nd-border: #e3e6ec;
      --nd-text: #171a20;
      --nd-sub: #626a78;
      --nd-accent: #2563eb;
      --nd-accent-hover: #1d4ed8;
      --nd-error: #b42318;
      --nd-shadow: 0 18px 48px rgba(20, 28, 45, .14);
    }
    @media (prefers-color-scheme: dark) {
      :root {
        --nd-bg: #0f1115;
        --nd-card: #171a20;
        --nd-border: #2a2f39;
        --nd-text: #f2f4f8;
        --nd-sub: #a1a8b5;
        --nd-accent: #5b8cff;
        --nd-accent-hover: #7aa2ff;
        --nd-error: #ff8a80;
        --nd-shadow: 0 22px 55px rgba(0, 0, 0, .48);
      }
    }
    html, body {
      margin: 0 !important;
      padding: 0 !important;
      width: 100% !important;
      height: 100% !important;
      overflow: hidden !important;
      background: var(--nd-bg) !important;
    }
    body > :not(#windrop-fido-overlay) {
      display: none !important;
      visibility: hidden !important;
    }
    #windrop-fido-overlay {
      position: fixed;
      inset: 0;
      z-index: 2147483647;
      display: flex;
      align-items: center;
      justify-content: center;
      box-sizing: border-box;
      padding: 24px;
      background: var(--nd-bg);
      color: var(--nd-text);
      font-family: "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", system-ui, sans-serif;
      -webkit-user-select: none;
      user-select: none;
    }
    .nd-card {
      width: 100%;
      max-width: 380px;
      box-sizing: border-box;
      padding: 28px 28px 22px;
      background: var(--nd-card);
      border: 1px solid var(--nd-border);
      border-radius: 16px;
      box-shadow: var(--nd-shadow);
      text-align: center;
    }
    .nd-logo {
      width: 42px;
      height: 42px;
      margin: 0 auto 14px;
      display: block;
      color: var(--nd-text);
    }
    .nd-kicker {
      margin: 0 0 6px;
      color: var(--nd-accent);
      font-size: 12px;
      font-weight: 600;
      letter-spacing: .08em;
      text-transform: uppercase;
    }
    .nd-title {
      margin: 0;
      font-size: 21px;
      font-weight: 650;
      line-height: 1.3;
    }
    .nd-desc {
      margin: 12px 0 20px;
      color: var(--nd-sub);
      font-size: 13px;
      line-height: 1.65;
    }
    .nd-btn {
      width: 100%;
      min-height: 42px;
      padding: 10px 16px;
      border: 0;
      border-radius: 10px;
      background: var(--nd-accent);
      color: #fff;
      font: inherit;
      font-size: 14px;
      font-weight: 600;
      cursor: pointer;
      transition: background .15s ease, opacity .15s ease;
    }
    .nd-btn:hover:not(:disabled) { background: var(--nd-accent-hover); }
    .nd-btn:disabled { opacity: .62; cursor: default; }
    .nd-status {
      min-height: 20px;
      margin: 12px 0 0;
      color: var(--nd-sub);
      font-size: 12px;
      line-height: 1.5;
    }
    .nd-status.error { color: var(--nd-error); }
    .nd-footer {
      margin: 16px 0 0;
      padding-top: 12px;
      border-top: 1px solid var(--nd-border);
      color: var(--nd-sub);
      font-size: 11px;
      letter-spacing: .02em;
    }
  `;
  function mount() {
    if (location.hostname !== 'gsa.apple.com') {
      window.ipc.postMessage(JSON.stringify({type:'error', code:'webview-origin'}));
      return;
    }
    if (document.getElementById('windrop-fido-overlay')) return;
    const style = document.createElement('style');
    style.textContent = css;
    document.head.appendChild(style);
    const overlay = document.createElement('div');
    overlay.id = 'windrop-fido-overlay';
    overlay.innerHTML = `
      <div class="nd-card">
        <svg class="nd-logo" viewBox="0 0 32 32" aria-hidden="true">
          <path fill="currentColor" d="M 16.0,6.32 C 17.97,6.32 19.35,6.75 20.5,7.12 L 26.3,2.46 C 26.96,1.92 28.0,2.03 28.1,3.23 L 28.87,12.6 C 29.81,13.78 30.5,16.1 30.5,19.0 C 30.5,26.29 23.59,29.89 16.0,29.89 C 8.41,29.89 1.5,26.29 1.5,19.0 C 1.5,16.1 2.19,13.78 3.13,12.6 L 3.9,3.23 C 4.0,2.03 5.04,1.92 5.7,2.46 L 11.5,7.12 C 12.65,6.75 14.03,6.32 16.0,6.32 Z"/>
          <circle cx="10.82" cy="18.56" r="1.75" fill="var(--nd-card)"/>
          <circle cx="21.18" cy="18.56" r="1.75" fill="var(--nd-card)"/>
        </svg>
        <p class="nd-kicker">windrop · Apple ID Plus</p>
        <h1 class="nd-title">${T('title')}</h1>
        <p class="nd-desc">${T('desc')}</p>
        <button id="windrop-fido-btn" class="nd-btn" type="button">${T('useKey')}</button>
        <p id="windrop-fido-status" class="nd-status" role="status"></p>
        <p class="nd-footer">${T('footer')}</p>
      </div>`;
    (document.body || document.documentElement).appendChild(overlay);
    const btn = document.getElementById('windrop-fido-btn');
    const status = document.getElementById('windrop-fido-status');
    const setStatus = (text, isError = false) => {
      status.textContent = text;
      status.classList.toggle('error', isError);
    };
    btn.addEventListener('click', async () => {
      btn.disabled = true;
      btn.textContent = T('waiting');
      setStatus(T('prompt'));
      try {
        const c = JSON.parse(CHALLENGE_JSON);
        const cred = await navigator.credentials.get({publicKey: {
          challenge: b64ToBytes(c.encoded),
          rpId: c.rpId,
          allowCredentials: c.credentials.map(id => ({type:'public-key', id: b64ToBytes(id)})),
          timeout: 120000,
          userVerification: 'preferred'
        }});
        const r = cred.response;
        const out = {
          credentialID: bufToB64(cred.rawId),
          authenticatorData: bufToB64(r.authenticatorData),
          signature: bufToB64(r.signature),
          clientData: bufToB64(r.clientDataJSON),
          userHandle: r.userHandle ? bufToB64(r.userHandle) : null
        };
        btn.textContent = T('verified');
        setStatus(T('continuing'));
        window.ipc.postMessage(JSON.stringify({type:'assertion', value: out}));
      } catch (e) {
        const cancelled = e && e.name === 'NotAllowedError';
        setStatus(cancelled ? T('cancelled') : T('failed'), true);
        btn.disabled = false;
        btn.textContent = T('retry');
        window.ipc.postMessage(JSON.stringify({type:'error', code: cancelled ? 'webview-fido-cancelled' : 'webview-fido-failed'}));
      }
    });
  }
  window.addEventListener('DOMContentLoaded', mount);
  if (document.readyState !== 'loading') setTimeout(mount, 300);
})();
"#
    .replace("__CHALLENGE__", &challenge)
    .replace("__LANG__", &serde_json::to_string(&std::env::var("APPLEID_LANG").unwrap_or_default())
        .unwrap_or_else(|_| "\"\"".into()));
    let state: Arc<Mutex<Option<Result<String, &'static str>>>> = Arc::new(Mutex::new(None));
    let ipc_state = state.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let join = std::thread::spawn(move || {
        let mut builder = EventLoopBuilder::new();
        builder.with_any_thread(true);
        let mut event_loop = builder.build();
        let window = match WindowBuilder::new()
            .with_title("windrop · Apple ID Plus")
            .with_inner_size(LogicalSize::new(460.0, 360.0))
            .with_resizable(false)
            .build(&event_loop)
        {
            Ok(window) => window,
            Err(_) => {
                let _ = done_tx.send(Err("webview-window"));
                return;
            }
        };
        let _ = window.set_always_on_top(true);
        window.set_focus();
        let _webview = match WebViewBuilder::new()
            .with_url("https://gsa.apple.com/robots.txt")
            .with_navigation_handler(|url| url.starts_with("https://gsa.apple.com/"))
            .with_initialization_script(script)
            .with_ipc_handler(move |request| {
                let value: serde_json::Value = match serde_json::from_str(request.body()) {
                    Ok(value) => value,
                    Err(_) => {
                        if let Ok(mut slot) = ipc_state.lock() {
                            if slot.is_none() {
                                *slot = Some(Err("fido-failed"));
                            }
                        }
                        return;
                    }
                };
                let outcome = match (value["type"].as_str(), value["value"].is_object()) {
                    (Some("assertion"), true) => Ok(value["value"].to_string()),
                    (Some("error"), _) => Err(match value["code"].as_str() {
                        Some("webview-origin") => "webview-origin",
                        Some("webview-fido-cancelled") => "fido-cancelled",
                        _ => "fido-failed",
                    }),
                    _ => Err("fido-failed"),
                };
                if let Ok(mut slot) = ipc_state.lock() {
                    if slot.is_none() {
                        *slot = Some(outcome);
                    }
                }
            })
            .build(&window)
        {
            Ok(webview) => webview,
            Err(_) => {
                let _ = done_tx.send(Err("webview-create"));
                return;
            }
        };
        let state = state.clone();
        event_loop.run_return(move |event, _, control_flow| {
            let _keep = &_webview;
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(100));
            if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
                if let Ok(mut slot) = state.lock() {
                    if slot.is_none() {
                        *slot = Some(Err("window-closed"));
                    }
                }
                *control_flow = ControlFlow::Exit;
                return;
            }
            let outcome = state.lock().ok().and_then(|mut slot| slot.take());
            if let Some(outcome) = outcome {
                let _ = done_tx.send(outcome);
                *control_flow = ControlFlow::Exit;
            }
        });
    });
    match done_rx.recv_timeout(Duration::from_secs(600)) {
        Ok(outcome) => {
            let _ = join.join();
            outcome
        }
        Err(_) => Err("webview-timeout"),
    }
}
