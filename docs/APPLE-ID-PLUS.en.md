# Apple ID Plus

[简体中文](APPLE-ID-PLUS.md)

Apple ID Plus is windrop's built-in account plugin for signing in to your Apple ID, getting an AirDrop identity, and syncing contacts on Windows. It uses the existing Apple ID settings page. When Apple asks for a hardware security key (FIDO), Windows opens a security dialog. Other accounts can still verify with a code from an Apple device or an SMS.

## Enable the plugin and sign in

1. Open **Settings → Plugins → Accounts**, select **Apple ID Plus**, and apply the change. The installer asks before adding the bundled Apple Root CA to this PC's trusted root store so WebView2 can verify its sign-in connection. This trust setting applies to all Windows users on the PC. On removal, the installer removes the certificate only if it recorded that it added it.
2. Under **Settings → Accounts**, enable **Apple ID Plus** in Apple ID settings, then select **Sign in with Apple ID…**. Enabling the plugin in the plugin list does not change your sign-in method by itself.
3. Wait for the Apple-issued AirDrop certificate and validation record. If the AirDrop token is temporarily unavailable, windrop tries again during later refreshes. Once the identity is ready, you can select **Contacts Only** for receiving.

You can also try Plus on an account with iCloud Advanced Data Protection (ADP). Sign-in and certificate issuance depend on Apple's verification of the account.

## Contacts and sign-in options

| Option | What it does |
| --- | --- |
| **Use an app-specific password for contacts** | Save an app-specific password under Apple ID settings, then select **Refresh identity** to sync iCloud contacts. This uses CardDAV instead of the contacts token obtained during sign-in. A failed sync keeps your previous contacts. Windows DPAPI protects the saved password for the current user; with TPM protection on, the password is protected together with the account. |
| **Disable request-header fallback** | Uses the iCloud 15.11 profile when no custom headers are set, without switching to other client profiles. Retries within the same profile and security-key, SMS, or device-code verification still work. Leave this at its default for normal use. |

You can also import contacts from a `.vcf` file. For more about importing identities and contacts, see [AirDrop Contacts Only](wiki/Apple-ID-Contacts-Only-en.md).

## Protect this account with TPM

**Enable TPM protection** is an optional setting in supported Windows GPUI builds. It is off by default and requires a working TPM 2.0. It binds your session, AirDrop token, and saved app-specific password to this Windows user and PC. AirDrop uses a new, non-exportable private key created inside the TPM. This protects against offline copying of credentials. Apple may still require a hardware security key at sign-in.

- **Already signed in:** Select **Enable TPM protection** in Apple ID Plus settings without signing out. windrop migrates eligible credentials and contact hashes and requests a new AirDrop certificate for the TPM key. Issuance may take a few minutes. After a successful migration, windrop removes the old software private key and sign-in credentials. On failure, it keeps the old identity; if Apple says the session expired, sign in again and retry.
- **First sign-in:** You can enable TPM protection before signing in to create a protected AirDrop identity.
- **Return to standard mode or remove Plus:** Sign out of the protected account first. The Plus switch stays on while the protected account depends on it for sign-in and renewal. After signing out, you can turn Plus off and sign in using the standard method. Sign out before importing an identity from a Mac as well.
- **Move PCs, reset the TPM, or reinstall Windows:** If the old credentials cannot be unlocked, sign in again on the new setup. Copying the old credential directory cannot restore the protected state.

## Troubleshooting

- **Signed in but no AirDrop identity yet:** Wait a few minutes, then select **Refresh identity** and check whether the certificate and validation record are ready.
- **Contact sync failed:** Make sure the app-specific password belongs to the active account, then select **Refresh identity** again. If the contacts token was not obtained during sign-in, sign in again to request it.
- **Error `-22410`:** This is a sign-in error from Apple and can involve the local Apple device registration. See [Support](SUPPORT.md) and check ADI as directed.
- **TPM migration failed:** Keep the existing account and note the error. The migration log is `%LOCALAPPDATA%\windrop\appleid-tpm-migration.log`. Share only the redacted stage and error code in a report.
