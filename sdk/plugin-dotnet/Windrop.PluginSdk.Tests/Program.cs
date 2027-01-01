// SPDX-License-Identifier: GPL-2.0-only
using System.Text.Json.Nodes;
using Windrop.PluginSdk;

int fails = 0;
void Check(bool ok, string what) { if (!ok) { fails++; Console.Error.WriteLine("FAIL: " + what); } }

// 1. CLI launch argument parsing
var opts = PluginLaunchOptions.Parse(["--address", "192.168.1.5", "--prefix", "24", "--name", "Desk", "--folder", @"C:\DL", "--data", @"C:\Data", "--extra", "1"]);
Check(opts.Address == "192.168.1.5" && opts.Prefix == 24 && opts.DeviceName == "Desk" &&
      opts.SaveFolder == @"C:\DL" && opts.DataFolder == @"C:\Data" && opts.ExtraArgs.SequenceEqual(["--extra", "1"]),
      "launch options parse");

// 2. Full NPP-User v3 command dispatch + event emission
var incoming = string.Join("\n", [
    """{"do":"config","values":{"port":5000}}""",
    """{"do":"look","on":true}""",
    """{"do":"network","address":"10.0.0.7","prefix":16}""",
    """{"do":"radio_yield","on":true}""",
    """{"do":"service_state","radio":"on","mode":"concurrent","channel":149,"stationTapId":"{GUID}"}""",
    """{"do":"send","id":"s1","peer":"p1","files":["a.txt"]}""",
    """{"do":"send_urls","id":"u1","peer":"p1","urls":["https://example.org"]}""",
    """{"do":"answer","id":"r1","accept":true}""",
    """{"do":"cancel","id":"r1"}""",
    """{"do":"quit"}""",
]);
var output = new StringWriter();
var error = new StringWriter();
var plugin = new TestPlugin();
await plugin.RunAsync(opts, new StringReader(incoming), output, error);

Check(plugin.Address == "10.0.0.7" && plugin.Prefix == 16 && plugin.Looking && plugin.RadioYield, "state updated");
Check(plugin.ServiceState?.StationTapId == "{GUID}" && plugin.ServiceState.Channel == 149, "service state parsed");
Check(plugin.LogItems.SequenceEqual([
    "config:5000",
    "look:True",
    "network:10.0.0.7/16",
    "yield:True",
    "state:on/concurrent/{GUID}",
    "send:s1:p1:a.txt",
    "urls:u1:p1:https://example.org",
    "answer:r1:True",
    "cancel:r1",
    "quit",
]), "all NPP-User v3 commands dispatched: " + string.Join(", ", plugin.LogItems));

var lines = output.ToString().Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
Check(lines.Any(l => l.Contains("\"event\":\"send\"") && l.Contains("\"id\":\"s1\"") && l.Contains("\"state\":\"sent\"")), "send event emitted");
Check(lines.Any(l => l.Contains("\"event\":\"send\"") && l.Contains("\"id\":\"u1\"") && l.Contains("\"state\":\"sent\"")), "send_urls event emitted");

// 3. RPC call/reply correlation & error propagation
var rpcOut = new StringWriter();
var rpcPlugin = new TestPlugin();
await rpcPlugin.RunAsync(opts, new StringReader(""), rpcOut, new StringWriter());
var clipTask = rpcPlugin.TestReadClipboardAsync();
var reqLine = rpcOut.ToString().Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Last();
var reqObj = (JsonObject)JsonNode.Parse(reqLine)!;
await rpcPlugin.DispatchAsync(new JsonObject { ["do"] = "reply", ["seq"] = (long)reqObj["seq"]!, ["ok"] = true, ["text"] = "hello" });
Check(await clipTask == "hello", "RPC call/reply succeeds");

bool rpcThrew = false;
var failTask = rpcPlugin.TestNotifyAsync();
var failReq = (JsonObject)JsonNode.Parse(rpcOut.ToString().Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Last())!;
await rpcPlugin.DispatchAsync(new JsonObject { ["do"] = "reply", ["seq"] = (long)failReq["seq"]!, ["ok"] = false, ["error"] = "permission: notify" });
try { await failTask; } catch (PluginRpcException ex) { rpcThrew = ex.Message == "permission: notify"; }
Check(rpcThrew, "RPC error propagates as PluginRpcException");

Console.WriteLine(fails == 0 ? "dotnet plugin sdk selftest: ok" : $"dotnet plugin sdk selftest: {fails} failed");
return fails == 0 ? 0 : 1;

sealed class TestPlugin : WindropPluginBase
{
    public readonly List<string> LogItems = [];
    public Task<string> TestReadClipboardAsync() => ReadClipboardAsync();
    public Task<JsonObject> TestNotifyAsync() => NotifyAsync("hi");

    protected override Task OnConfigAsync(JsonObject values, CancellationToken ct)
    {
        LogItems.Add($"config:{values["port"]}");
        return Task.CompletedTask;
    }
    protected override Task OnLookAsync(bool on, CancellationToken ct) { LogItems.Add($"look:{on}"); return Task.CompletedTask; }
    protected override Task OnNetworkAsync(string address, int prefix, CancellationToken ct) { LogItems.Add($"network:{address}/{prefix}"); return Task.CompletedTask; }
    protected override Task OnRadioYieldAsync(bool on, CancellationToken ct) { LogItems.Add($"yield:{on}"); return Task.CompletedTask; }
    protected override Task OnServiceStateAsync(ServiceStateSnapshot state, CancellationToken ct) { LogItems.Add($"state:{state.Radio}/{state.Mode}/{state.StationTapId}"); return Task.CompletedTask; }
    protected override Task OnSendAsync(string sendId, string peer, IReadOnlyList<string> files, CancellationToken ct)
    {
        LogItems.Add($"send:{sendId}:{peer}:{string.Join("|", files)}");
        EmitSend(sendId, "sent");
        return Task.CompletedTask;
    }
    protected override Task OnSendUrlsAsync(string sendId, string peer, IReadOnlyList<string> urls, CancellationToken ct)
    {
        LogItems.Add($"urls:{sendId}:{peer}:{string.Join("|", urls)}");
        EmitSend(sendId, "sent");
        return Task.CompletedTask;
    }
    protected override Task OnAnswerAsync(string requestId, bool accept, CancellationToken ct) { LogItems.Add($"answer:{requestId}:{accept}"); return Task.CompletedTask; }
    protected override Task OnCancelAsync(string transferId, CancellationToken ct) { LogItems.Add($"cancel:{transferId}"); return Task.CompletedTask; }
    protected override Task OnQuitAsync(CancellationToken ct) { LogItems.Add("quit"); return Task.CompletedTask; }
}
