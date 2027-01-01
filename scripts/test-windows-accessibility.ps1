param([Parameter(Mandatory=$true)][string]$Exe,[ValidateSet("offer","keyboard","settings","wifi","fonts","fonts-dark","arabic-home","arabic-settings","arabic-wifi","star-light","star-dark","star-ar")][string]$Mode="offer",[string]$CaptureDir="")
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
if ($Mode -eq 'offer') {
    $pe=[Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Resolve-Path $Exe).Path))
    $manifest=[regex]::Match($pe,'(?s)<assembly\s[^>]*>.*?</assembly>').Value
    foreach ($required in 'Microsoft.Windows.Common-Controls','6.0.0.0','8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a','PerMonitorV2') {
        if (!$manifest.Contains($required)) { throw "Missing manifest declaration: $required" }
    }
    $pe=$null
    "PASS: GPUI embeds the Windows compatibility, DPI and common controls declarations"
}
$env:LOCALAPPDATA="$env:RUNNER_TEMP/windrop-uia"
$env:APPDATA=$env:LOCALAPPDATA
$argsList = '--snapshot --one-peer --locale=en'
if ($Mode -eq 'wifi') { $argsList = '--snapshot --wifi --locale=zh-Hant' }
if ($Mode -eq 'settings') { $argsList += ' --mcp-page --mcp-active' }
if ($Mode -eq 'fonts') { $argsList = '--snapshot --settings --locale=zh' }
if ($Mode -eq 'fonts-dark') { $argsList = '--snapshot --settings --locale=en --dark' }
if ($Mode -eq 'arabic-home') { $argsList = '--snapshot --one-peer --locale=ar' }
if ($Mode -eq 'arabic-settings') { $argsList = '--snapshot --settings --locale=ar --dark' }
if ($Mode -eq 'arabic-wifi') { $argsList = '--snapshot --wifi --locale=ar' }
if ($Mode -eq 'star-light') { $argsList = '--snapshot --one-peer --locale=zh --star-prompt' }
if ($Mode -eq 'star-dark') { $argsList = '--snapshot --one-peer --locale=en --dark --star-prompt' }
if ($Mode -eq 'star-ar') { $argsList = '--snapshot --one-peer --locale=ar --star-prompt' }
$proc=Start-Process -FilePath $Exe -ArgumentList $argsList -PassThru
try {
    $until = (Get-Date).AddSeconds(35)
    do {
        Start-Sleep -Milliseconds 500
        $proc.Refresh()
        if ($proc.HasExited) { throw "Demo exited $($proc.ExitCode)" }
        if ($proc.MainWindowHandle -eq [IntPtr]::Zero) { continue }
        $root=[System.Windows.Automation.AutomationElement]::FromHandle($proc.MainWindowHandle)
        $all=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        $access=$all | Where-Object { $_.Current.AutomationId -eq 'control-91201' } | Select-Object -First 1
        $decline=$all | Where-Object { $_.Current.AutomationId -eq 'control-6000' } | Select-Object -First 1
        $wifi = $all | Where-Object { $_.Current.AutomationId -eq 'control-10002' } | Select-Object -First 1
        if ($Mode -like 'fonts*' -or $Mode -eq 'arabic-settings') {
            $picker = $all | Where-Object { $_.Current.AutomationId -eq 'control-94518' } | Select-Object -First 1
        }
        if ($Mode -like 'star-*') {
            $dismiss = $all | Where-Object { $_.Current.AutomationId -eq 'control-96522' } | Select-Object -First 1
        }
    } until (($Mode -like 'star-*' -and $dismiss) -or ($Mode -eq 'arabic-home' -and $decline) -or ($Mode -eq 'arabic-settings' -and $picker) -or ($Mode -eq 'arabic-wifi' -and $wifi) -or ($Mode -like 'fonts*' -and $picker) -or ($Mode -eq 'settings' -and $access) -or ($Mode -eq 'wifi' -and $wifi) -or ($Mode -in 'offer','keyboard' -and $decline) -or (Get-Date) -gt $until)
    if (!$root) { throw "Demo window did not open" }
    if ($Mode -like 'fonts*') {
        if (!$picker) { throw 'Missing interface font button' }
        $picker.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        $until = (Get-Date).AddSeconds(20)
        do {
            Start-Sleep -Milliseconds 400
            $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            $option = $all | Where-Object { $_.Current.AutomationId -eq 'control-1900001' } | Select-Object -First 1
        } until ($option -or (Get-Date) -gt $until)
        if (!$option) { throw 'No usable local font in picker' }
    }
    if ($CaptureDir) {
        Start-Sleep -Milliseconds 500
        Add-Type -AssemblyName System.Drawing
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class DemoCapture {
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT r);
    public struct RECT { public int Left, Top, Right, Bottom; }
}
"@
        $r=New-Object DemoCapture+RECT
        if (![DemoCapture]::GetWindowRect($proc.MainWindowHandle,[ref]$r)) { throw 'Missing demo bounds' }
        $bitmap=New-Object Drawing.Bitmap ($r.Right-$r.Left),($r.Bottom-$r.Top)
        $graphics=[Drawing.Graphics]::FromImage($bitmap)
        $dc=$graphics.GetHdc()
        try {
            if (![DemoCapture]::PrintWindow($proc.MainWindowHandle,$dc,2)) {throw 'Could not capture demo'}
        } finally {
            $graphics.ReleaseHdc($dc)
            $graphics.Dispose()
        }
        $dir=New-Item -Force -ItemType Directory -Path $CaptureDir
        $bitmap.Save((Join-Path $dir.FullName "$Mode.png"),[Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
    }
    if ($Mode -like 'fonts*') {
        "PASS: opened the local font picker: $($option.Current.Name)"
        return
    }
    if ($Mode -like 'star-*') {
        if (!$dismiss -or !($all | Where-Object { $_.Current.AutomationId -eq 'control-96521' -and $_.Current.Name -match 'GitHub' })) {
            throw 'Missing star action or dismiss control'
        }
        $dismiss.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Start-Sleep -Milliseconds 750
        $after = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        if ($after | Where-Object { $_.Current.AutomationId -in 'control-96521','control-96522' }) {
            throw 'Star prompt still visible after dismiss'
        }
        "PASS: star action accessible and dismissible in $Mode"
        return
    }
    if ($Mode -like 'arabic-*') {
        if (!($all | Where-Object { $_.Current.Name -match '[\u0621-\u064a]' } | Select-Object -First 1)) {
            throw "No Arabic text in the $Mode accessibility tree"
        }
        "PASS: Arabic labels in $Mode"
        return
    }
    "nodes=$($all.Count)"
    foreach ($node in $all) {
        "$($node.Current.ControlType.ProgrammaticName) $($node.Current.Name) kb=$($node.Current.IsKeyboardFocusable) id=$($node.Current.AutomationId)"
    }
    if ($Mode -eq 'wifi') {
        $words = Get-Content -LiteralPath "$PSScriptRoot/../app/locales/zh-Hant.json" -Encoding UTF8 -Raw | ConvertFrom-Json
        function CheckNetwork($nodes, $id, $ssid, $action) {
            $control = $nodes | Where-Object { $_.Current.AutomationId -eq "control-$id" } | Select-Object -First 1
            if (!$control -or !$control.Current.IsKeyboardFocusable -or
                !$control.Current.Name.StartsWith($ssid) -or !$control.Current.Name.Contains($words.$action)) {
                throw "Missing $ssid / $action on control-$id"
            }
        }
        CheckNetwork $all 934 'Office-5G' 'wifi.disconnect'
        CheckNetwork $all 10001 'Home-WiFi' 'wifi.connect'
        CheckNetwork $all 10002 'Guest-5G' 'wifi.connect'
        CheckNetwork $all 10003 'CoffeeShop-Free' 'wifi.connect'
        CheckNetwork $all 12001 'Home-WiFi' 'wifi.autoConnect'
        CheckNetwork $all 14001 'Home-WiFi' 'wifi.forget'
        CheckNetwork $all 20001 'Home-WiFi' 'wifi.connect'
        $wifi.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        $until = (Get-Date).AddSeconds(8)
        do {
            Start-Sleep -Milliseconds 350
            $after = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
            $password = $after | Where-Object { $_.Current.IsPassword -and $_.Current.Name.StartsWith('Guest-5G') } | Select-Object -First 1
        } until ($password -or (Get-Date) -gt $until)
        $after | Where-Object { $_.Current.IsPassword -or $_.Current.AutomationId -in 'control-16002','control-18002' } |
            ForEach-Object { "expanded: $($_.Current.Name) protected=$($_.Current.IsPassword) id=$($_.Current.AutomationId)" }
        if (!$password -or !$password.Current.Name.Contains($words.'wifi.password')) { throw 'Missing network name on protected field' }
        CheckNetwork $after 16002 'Guest-5G' 'wifi.connect'
        CheckNetwork $after 18002 'Guest-5G' 'wifi.autoConnect'
        "PASS: zh-Hant Wi-Fi controls and protected field identify their networks via UI Automation"
        return
    }
    if ($Mode -eq 'settings') {
        if (!$access -or !$access.Current.Name -or !$access.Current.IsKeyboardFocusable) { throw 'Missing write toggle' }
        $toggle=$access.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
        if ($toggle.Current.ToggleState -ne 'On') {throw 'Expected write toggle on in fixture'}
        $toggle.Toggle()
        Start-Sleep -Milliseconds 700
        if ($toggle.Current.ToggleState -ne 'Off') {throw 'Toggle state did not change'}
        "PASS: Windows UI Automation read and changed the demo write toggle"
        return
    }
    $unnamed=@($all | Where-Object { $_.Current.IsKeyboardFocusable -and !$_.Current.Name })
    if ($unnamed.Count) { throw "Unnamed keyboard controls: $($unnamed.Count)" }
    if (!$decline -or !$decline.Current.IsKeyboardFocusable -or $decline.Current.Name -notmatch 'iPhone') {
        throw 'Missing keyboard-accessible offer or sender'
    }
    $tabs=@($all | Where-Object { $_.Current.AutomationId -like 'navigation-*' -and $_.Current.Name })
    if ($tabs.Count -lt 2) { throw 'Missing named navigation controls' }
    if ($Mode -eq 'keyboard') {
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class DemoKey {
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr window, uint message, int key, int flags);
}
"@
        function Press([int]$Key) {
            if (![DemoKey]::PostMessageW($proc.MainWindowHandle, 256, $Key, 1)) {throw 'Key down failed'}
            Start-Sleep -Milliseconds 120
            if (![DemoKey]::PostMessageW($proc.MainWindowHandle, 257, $Key, -1073741823)) {throw 'Key up failed'}
            Start-Sleep -Milliseconds 500
        }
        $accept=$all | Where-Object { $_.Current.AutomationId -eq 'control-6001' } | Select-Object -First 1
        $accept.SetFocus()
        Start-Sleep -Milliseconds 300
        Press 9
        "Focus after Tab: $([System.Windows.Automation.AutomationElement]::FocusedElement.Current.AutomationId)"
        if (!$decline.Current.HasKeyboardFocus) {throw 'Tab did not reach Decline'}
        $accept.SetFocus()
        Start-Sleep -Milliseconds 300
        Press 13
        $after=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
        foreach ($node in $after) { "$($node.Current.ControlType.ProgrammaticName) $($node.Current.Name)" }
        if (!($after | Where-Object { $_.Current.ControlType.ProgrammaticName -eq 'ControlType.ProgressBar' })) { throw 'No transfer progress after Enter' }
        "PASS: keyboard Tab and Enter accepted the demo offer and exposed progress"
        return
    }
    $decline.SetFocus()
    Start-Sleep -Milliseconds 400
    $decline.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Start-Sleep -Milliseconds 1200
    $proc.Refresh()
    if ($proc.HasExited) { throw 'Demo crashed' }
    $after=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    if (!$after.Count -or ($after | Where-Object { $_.Current.AutomationId -eq 'control-6000' })) {
        throw 'Decline did not dismiss the demo offer'
    }
    "PASS: Windows UI Automation focused and declined the offer"
} finally {
    if (!$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
}
