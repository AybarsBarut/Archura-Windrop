# Apple ID and Contacts Only (experimental)

[简体中文](Apple-ID-Contacts-Only) · English

## Why you might want it

By default this PC is a "stranger" to AirDrop. That means:

- iPhones see this PC only while their AirDrop is set to **Everyone for 10 Minutes**;
- iPhones set to **Contacts Only** don't see it and don't take what you send.

Apple devices decide "is this a contact?" with an AirDrop certificate issued by Apple. A Mac signed in to an Apple ID has one. windrop can get one for this PC too, **so it behaves like your Mac**:

- on your own iPhone, the PC shows up like one of your Macs;
- an iPhone set to Contacts Only sees the PC as long as your Apple ID's e-mail or phone number is in its contacts.

AirDrop works fine without this; you just have to ask people to set AirDrop to Everyone for 10 Minutes.

## Turning it on

1. Open **Settings → Accounts** from the left sidebar and turn on **Apple ID and Contacts Only** (Experimental) at the top.
2. Under **Who can send to me**, choose **Contacts Only**.
3. Get an "AirDrop identity" in one of the two ways below.

Afterwards you can also use the status dropdown at the top of the main panel to switch between **Receiving Off / Contacts Only / Everyone**.

## Way 1: Sign in with Apple ID

Click **Sign in with Apple ID…**, enter your Apple ID (e-mail or phone) and password, then the 6-digit code shown on your Apple devices or sent to your phone.

- windrop asks Apple for an AirDrop certificate as a Mac does, renews it automatically, and reads your iCloud contacts.
- After signing in, you can also click **Import contacts (.vcf)…** at any time to add or refresh your contacts list.
- **The first sign-in** downloads a component of iCloud for Windows from Apple (about 160 MB, once; iCloud is not installed). It can take a few minutes.
- **The password is used once and never stored**; the session is kept encrypted for your Windows account on this PC. Your Apple ID and password go only to Apple.
- Sign-in is based on WirDrop (MIT).

### Apple ID Plus (`v3.3.5+`, optional, for hardware security keys)

If your Apple ID uses **hardware security keys (FIDO)**, standard sign-in is rejected by Apple. Starting in `v3.3.5`, you can try the optional **Apple ID Plus** account plugin ([#541](https://github.com/AybarsBarut/Archura-Windrop/issues/541); see the [Apple ID Plus guide](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/APPLE-ID-PLUS.en.md)):

1. Select the built-in **Apple ID Plus** plugin under **Settings → Plugins → Accounts** and apply changes.
2. Go back to **Settings → Accounts** and **explicitly enable Apple ID Plus** in Apple ID settings before signing in.

Enabling the plugin in the plugin list does not change the sign-in method by itself. For standard sign-in, turn the Plus switch off. If TPM protection is enabled, sign out of the protected Apple ID before turning Plus off or removing the plugin.

### Common sign-in failures

| Message / symptom | Cause and fix |
|---|---|
| Mentions **Advanced Data Protection (ADP)** or FIDO / hardware security keys (error `-22410`) | Apple's legacy sign-in rejects such accounts. For FIDO security keys you can try optional **Apple ID Plus** (`v3.3.5+`), or use "Import from a Mac" instead ([#98](https://github.com/AybarsBarut/Archura-Windrop/issues/98); security-key support: [#89](https://github.com/AybarsBarut/Archura-Windrop/issues/89)) |
| "Apple does not accept iCloud for Windows 7.21's component for this account" | A known current limit. For now import a certificate from a Mac, or receive from Everyone |
| "AOSKit.dll was replaced by a newer iCloud's 64-bit one" | Delete the folder `%LOCALAPPDATA%\WirDrop\icloud` and sign in again; it's downloaded again |
| `-22410` without Advanced Data Protection | Data left by an old iTunes / iCloud on the PC can cause it. Newer versions move it to a backup and try again, so update first ([#244](https://github.com/AybarsBarut/Archura-Windrop/issues/244)) |
| HTTP 503, HTTP 401, or `-22410` after entering custom headers | Check **Sign-in headers (advanced)**: Client Info and User-Agent must describe the same macOS version. If unsure, clear both and try the defaults |
| `HTTP 405` when signing in with an SMS code | Older versions called a retired SMS endpoint; v3.1.1 switched to Apple's current endpoint and falls back to an Apple-device code if SMS cannot be sent ([#421](https://github.com/AybarsBarut/Archura-Windrop/issues/421)) |
| The network blipped while waiting for the certificate | It retries every 15 seconds, up to 4 more times ([#155](https://github.com/AybarsBarut/Archura-Windrop/issues/155)) |
| Anything else | Settings → Accounts → **Export sign-in log…** (redacted) and attach it to an issue (see [Diagnostics and feedback](Diagnostics-and-Feedback-en)) |

## Way 2: Import from a Mac

For people with a Mac signed in to their Apple ID, or when Apple ID sign-in doesn't work.

1. On the Mac, export `certificate.pem`, `key.pem` and `validation_record.cms` with seemoo-lab's [airdrop-keychain-extractor](https://github.com/seemoo-lab/airdrop-keychain-extractor) (SIP must be partly off for it).
2. In **Settings → Accounts**, click **Import from a Mac…**, pick the folder with those three files and, optionally, your contacts as a `.vcf`. If `key.pem` is encrypted (the extractor asks for a passphrase when it writes it), a passphrase field appears automatically so you can unlock it on import.
3. To add or refresh the contacts later, click **Import contacts (.vcf)…**. This also works if you signed in with an Apple ID.
4. Export again when the certificate expires.

The importer checks that the key belongs to the certificate, that the certificate has not expired and that the record holds e-mail or phone hashes, and keeps the previous identity if anything fails. `key.pem` may be OpenSSL's traditional encrypted format (what the extractor writes) or PKCS#8.

## Limits to know about

- This is an **experimental feature**. Sign-in can stop working for a while when Apple changes its sign-in service.
- On the receiving side, the Contacts Only filter reads the sender's validation record but doesn't verify Apple's signature: **it's a filter, not proof of identity**.
- The **Contacts** level of auto-accept (your own devices and contacts accepted without asking) also needs an identity.
- To remove the identity: Settings → Accounts → **Sign out / remove**. Only Everyone works afterwards.
- With the experimental switch at the top off, only Everyone is used; an existing identity is kept but not used.
