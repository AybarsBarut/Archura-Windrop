// SPDX-License-Identifier: GPL-2.0-only
// windrop's entry in the Windows 11 Explorer context menu ("用 windrop 发送"
// on the first level, not under "Show more options"). Windows 11 only shows
// verbs from packaged apps there, so this IExplorerCommand is declared by a
// sparse package (installer\sparse\AppxManifest.xml) whose external location
// is the install folder. Invoking it starts windrop.exe --send with the
// selected paths; the client takes it from there.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <shlwapi.h>
#include <string>
#include <utility>
#include <vector>
#include <new>

// {8F4B9E21-3C1A-4D7E-A2B6-9E5C1D8F4A32}, also in AppxManifest.xml.
static const CLSID CLSID_WindropSend = {0x8f4b9e21, 0x3c1a, 0x4d7e, {0xa2, 0xb6, 0x9e, 0x5c, 0x1d, 0x8f, 0x4a, 0x32}};

static HMODULE g_module;
static LONG g_objects;

static std::wstring folder()
{
    wchar_t path[MAX_PATH * 2];
    DWORD n = GetModuleFileNameW(g_module, path, ARRAYSIZE(path));
    std::wstring s(path, n);
    return s.substr(0, s.find_last_of(L'\\'));
}

static std::wstring exe() { return folder() + L"\\windrop.exe"; }

// The running client writes the same localized label used by the classic
// verb. Before first launch (or during an update), retain a Windows fallback.
static HRESULT menu_title(LPWSTR *name)
{
    wchar_t label[96] = {};
    DWORD labelSize = sizeof label;
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\windrop", L"SendMenuTitle",
                     RRF_RT_REG_SZ, nullptr, label, &labelSize) == ERROR_SUCCESS && label[0])
        return SHStrDupW(label, name);
    wchar_t v[8] = {};
    DWORD size = sizeof v;
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\windrop", L"Language", RRF_RT_REG_SZ, nullptr, v, &size) == ERROR_SUCCESS)
    {
        if (lstrcmpW(v, L"tr") == 0) return SHStrDupW(L"Archura Windrop ile gönder", name);
        if (lstrcmpW(v, L"zh") == 0) return SHStrDupW(L"用 Archura Windrop 发送", name);
        if (lstrcmpW(v, L"en") == 0) return SHStrDupW(L"Send with Archura Windrop", name);
    }
    LANGID lang = GetUserDefaultUILanguage();
    switch (PRIMARYLANGID(lang))
    {
        case LANG_TURKISH: return SHStrDupW(L"Archura Windrop ile gönder", name);
        case LANG_CHINESE: return SHStrDupW(SUBLANGID(lang) == SUBLANG_CHINESE_SIMPLIFIED ||
            SUBLANGID(lang) == SUBLANG_CHINESE_SINGAPORE ? L"用 Archura Windrop 发送" : L"使用 Archura Windrop 傳送", name);
        case LANG_FRENCH: return SHStrDupW(L"Envoyer avec Archura Windrop", name);
        case LANG_SPANISH: return SHStrDupW(L"Enviar con Archura Windrop", name);
        case LANG_KOREAN: return SHStrDupW(L"Archura Windrop으로 보내기", name);
        case LANG_JAPANESE: return SHStrDupW(L"Archura Windropで送信", name);
        default: return SHStrDupW(L"Send with Archura Windrop", name);
    }
}

static void quote(std::wstring &cmd, const std::wstring &arg)
{
    // CommandLineToArgvW rules: backslashes before a quote are doubled.
    cmd += L" \"";
    size_t slashes = 0;
    for (wchar_t c : arg) {
        if (c == L'\\') { slashes++; continue; }
        if (c == L'"') cmd.append(slashes * 2 + 1, L'\\');
        else cmd.append(slashes, L'\\');
        slashes = 0;
        cmd += c;
    }
    cmd.append(slashes * 2, L'\\');
    cmd += L'"';
}

// CreateProcessW enforces a 32,767 UTF-16 code-unit ceiling on lpCommandLine.
// Split large multi-file selections below that ceiling so right-click sending
// hundreds of files does not fail with ERROR_FILENAME_EXCED_RANGE.
static constexpr size_t kMaxBatchCommandChars = 30000;

static std::vector<std::wstring> build_command_batches(
    const std::wstring &app,
    const std::vector<std::wstring> &paths,
    size_t max_chars = kMaxBatchCommandChars)
{
    std::vector<std::wstring> batches;
    if (paths.empty()) return batches;

    std::wstring prefix;
    quote(prefix, app);
    prefix += L" --send";

    std::wstring current = prefix;
    size_t in_batch = 0;
    for (const auto &path : paths) {
        std::wstring arg;
        quote(arg, path);
        if (in_batch > 0 && current.size() + arg.size() > max_chars) {
            batches.push_back(std::move(current));
            current = prefix;
            in_batch = 0;
        }
        current += arg;
        in_batch++;
    }
    if (in_batch > 0) batches.push_back(std::move(current));
    return batches;
}

class SendCommand final : public IExplorerCommand {
    LONG _refs = 1;
public:
    SendCommand() { InterlockedIncrement(&g_objects); }
    ~SendCommand() { InterlockedDecrement(&g_objects); }

    IFACEMETHODIMP QueryInterface(REFIID riid, void **ppv) override
    {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IExplorerCommand) {
            *ppv = static_cast<IExplorerCommand *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    IFACEMETHODIMP_(ULONG) AddRef() override { return InterlockedIncrement(&_refs); }
    IFACEMETHODIMP_(ULONG) Release() override
    {
        LONG r = InterlockedDecrement(&_refs);
        if (!r) delete this;
        return r;
    }

    IFACEMETHODIMP GetTitle(IShellItemArray *, LPWSTR *name) override
    {
        return menu_title(name);
    }
    IFACEMETHODIMP GetIcon(IShellItemArray *, LPWSTR *icon) override
    {
        return SHStrDupW((exe() + L",0").c_str(), icon);
    }
    IFACEMETHODIMP GetToolTip(IShellItemArray *, LPWSTR *tip) override
    {
        *tip = nullptr;
        return E_NOTIMPL;
    }
    IFACEMETHODIMP GetCanonicalName(GUID *guid) override
    {
        *guid = CLSID_WindropSend;
        return S_OK;
    }
    IFACEMETHODIMP GetState(IShellItemArray *items, BOOL, EXPCMDSTATE *state) override
    {
        // Only things on disk can be sent (not Control Panel items and the like).
        *state = ECS_ENABLED;
        if (items) {
            SFGAOF attrs = 0;
            if (SUCCEEDED(items->GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FILESYSTEM, &attrs)) &&
                !(attrs & SFGAO_FILESYSTEM))
                *state = ECS_HIDDEN;
        }
        return S_OK;
    }
    IFACEMETHODIMP Invoke(IShellItemArray *items, IBindCtx *) override
    {
        if (!items) return E_INVALIDARG;
        DWORD count = 0;
        if (FAILED(items->GetCount(&count))) return E_FAIL;

        std::vector<std::wstring> paths;
        paths.reserve(count);
        for (DWORD i = 0; i < count; i++) {
            IShellItem *item = nullptr;
            if (FAILED(items->GetItemAt(i, &item))) continue;
            LPWSTR path = nullptr;
            if (SUCCEEDED(item->GetDisplayName(SIGDN_FILESYSPATH, &path)) && path) {
                paths.emplace_back(path);
                CoTaskMemFree(path);
            }
            item->Release();
        }
        if (paths.empty()) return S_OK;

        std::wstring app = exe();
        auto batches = build_command_batches(app, paths);
        for (size_t i = 0; i < batches.size(); i++) {
            STARTUPINFOW si = {sizeof si};
            PROCESS_INFORMATION pi = {};
            if (!CreateProcessW(app.c_str(), &batches[i][0], nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi))
                return HRESULT_FROM_WIN32(GetLastError());
            // The client brings its own window forward; let it.
            if (i == 0) AllowSetForegroundWindow(pi.dwProcessId);
            // Serialize multi-batch forwarding so subsequent chunks preserve order
            // without delaying past the client's short auto-dispatch window.
            if (i + 1 < batches.size()) WaitForSingleObject(pi.hProcess, 150);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        return S_OK;
    }
    IFACEMETHODIMP GetFlags(EXPCMDFLAGS *flags) override
    {
        *flags = ECF_DEFAULT;
        return S_OK;
    }
    IFACEMETHODIMP EnumSubCommands(IEnumExplorerCommand **e) override
    {
        *e = nullptr;
        return E_NOTIMPL;
    }
};

class Factory final : public IClassFactory {
public:
    IFACEMETHODIMP QueryInterface(REFIID riid, void **ppv) override
    {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown || riid == IID_IClassFactory) {
            *ppv = static_cast<IClassFactory *>(this);
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }
    IFACEMETHODIMP_(ULONG) AddRef() override { return 2; }
    IFACEMETHODIMP_(ULONG) Release() override { return 1; }
    IFACEMETHODIMP CreateInstance(IUnknown *outer, REFIID riid, void **ppv) override
    {
        if (outer) return CLASS_E_NOAGGREGATION;
        auto *cmd = new (std::nothrow) SendCommand();
        if (!cmd) return E_OUTOFMEMORY;
        HRESULT hr = cmd->QueryInterface(riid, ppv);
        cmd->Release();
        return hr;
    }
    IFACEMETHODIMP LockServer(BOOL lock) override
    {
        if (lock) InterlockedIncrement(&g_objects);
        else InterlockedDecrement(&g_objects);
        return S_OK;
    }
};

static Factory g_factory;

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID)
{
    if (reason == DLL_PROCESS_ATTACH) {
        g_module = module;
        DisableThreadLibraryCalls(module);
    }
    return TRUE;
}

STDAPI DllGetClassObject(REFCLSID clsid, REFIID riid, void **ppv)
{
    if (clsid != CLSID_WindropSend) {
        *ppv = nullptr;
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    return g_factory.QueryInterface(riid, ppv);
}

STDAPI DllCanUnloadNow() { return g_objects ? S_FALSE : S_OK; }
