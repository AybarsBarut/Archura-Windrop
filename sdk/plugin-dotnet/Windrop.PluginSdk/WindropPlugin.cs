// SPDX-License-Identifier: GPL-2.0-only
using System.Collections.Concurrent;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Windrop.PluginSdk;

/// <summary>Parsed command-line launch arguments passed by windrop to an out-of-process plugin.</summary>
public sealed record PluginLaunchOptions(
    string Address,
    int Prefix,
    string DeviceName,
    string SaveFolder,
    string DataFolder,
    IReadOnlyList<string> ExtraArgs)
{
    public static PluginLaunchOptions Parse(string[] args)
    {
        string address = "", name = "", folder = "", data = "";
        int prefix = 24;
        var extra = new List<string>();
        for (int i = 0; i < args.Length; i++)
        {
            string? Next() => i + 1 < args.Length ? args[++i] : null;
            switch (args[i])
            {
                case "--address": address = Next() ?? ""; break;
                case "--prefix":
                    if (int.TryParse(Next(), out var p) && p is >= 0 and <= 32) prefix = p;
                    break;
                case "--name": name = Next() ?? ""; break;
                case "--folder": folder = Next() ?? ""; break;
                case "--data": data = Next() ?? ""; break;
                default: extra.Add(args[i]); break;
            }
        }
        return new(address, prefix, name, folder, data, extra);
    }
}

/// <summary>Sanitized radio/service state snapshot pushed to NPP-User v3 plugins with the "service-state" permission.</summary>
public sealed record ServiceStateSnapshot(
    string Radio,
    string Mode,
    string EffectiveMode,
    bool ModeChanging,
    int Channel,
    string Wifi,
    bool Deaf,
    string StationTapId,
    string Card,
    JsonObject Raw)
{
    public static ServiceStateSnapshot FromMessage(JsonObject o) => new(
        Radio: (string?)o["radio"] ?? "",
        Mode: (string?)o["mode"] ?? "",
        EffectiveMode: (string?)o["effectiveMode"] ?? "",
        ModeChanging: (bool?)o["modeChanging"] ?? false,
        Channel: (int?)o["channel"] ?? 0,
        Wifi: (string?)o["wifi"] ?? "",
        Deaf: (bool?)o["deaf"] ?? false,
        StationTapId: (string?)o["stationTapId"] ?? "",
        Card: (string?)o["card"] ?? "",
        Raw: (JsonObject)o.DeepClone());
}

/// <summary>Exception thrown when a host RPC call returns ok: false.</summary>
public sealed class PluginRpcException(string message) : Exception(message);

/// <summary>
/// Base class for NPP-User v3 .NET plugins. Subclass, override the On* handlers you need,
/// and invoke <see cref="RunAsync(string[], CancellationToken)"/> from Program.Main.
/// </summary>
public abstract class WindropPluginBase
{
    readonly object _writeLock = new();
    readonly ConcurrentDictionary<long, TaskCompletionSource<JsonObject>> _pending = new();
    long _nextSeq;
    TextReader? _reader;
    TextWriter? _writer;
    TextWriter? _error;

    public PluginLaunchOptions Launch { get; private set; } = new("", 24, "", "", "", []);
    public JsonObject Config { get; private set; } = new();
    public string Address { get; private set; } = "";
    public int Prefix { get; private set; } = 24;
    public bool Looking { get; private set; }
    public bool RadioYield { get; private set; }
    public ServiceStateSnapshot? ServiceState { get; private set; }

    public Task RunAsync(string[] args, CancellationToken ct = default)
    {
        Console.InputEncoding = Encoding.UTF8;
        Console.OutputEncoding = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false);
        return RunAsync(PluginLaunchOptions.Parse(args), Console.In, Console.Out, Console.Error, ct);
    }

    public async Task RunAsync(
        PluginLaunchOptions options,
        TextReader input,
        TextWriter output,
        TextWriter error,
        CancellationToken ct = default)
    {
        Launch = options;
        Address = options.Address;
        Prefix = options.Prefix;
        _reader = input;
        _writer = output;
        _error = error;

        while (!ct.IsCancellationRequested)
        {
            var line = await _reader.ReadLineAsync(ct).ConfigureAwait(false);
            if (line is null) break;
            if (string.IsNullOrWhiteSpace(line)) continue;
            JsonObject? msg;
            try { msg = JsonNode.Parse(line) as JsonObject; }
            catch (JsonException) { continue; }
            if (msg is null) continue;
            if (!await DispatchAsync(msg, ct).ConfigureAwait(false)) break;
        }
    }

    /// <summary>Dispatches one incoming JSON command from the host. Returns false on "quit".</summary>
    public async Task<bool> DispatchAsync(JsonObject message, CancellationToken ct = default)
    {
        var cmd = (string?)message["do"];
        switch (cmd)
        {
            case "reply":
                if (message["seq"] is JsonValue sv && sv.TryGetValue<long>(out var seq) &&
                    _pending.TryRemove(seq, out var tcs))
                    tcs.TrySetResult((JsonObject)message.DeepClone());
                return true;

            case "config":
                Config = message["values"] is JsonObject vals ? (JsonObject)vals.DeepClone() : new JsonObject();
                await OnConfigAsync(Config, ct).ConfigureAwait(false);
                return true;

            case "look":
                Looking = (bool?)message["on"] ?? false;
                await OnLookAsync(Looking, ct).ConfigureAwait(false);
                return true;

            case "send":
            {
                var id = (string?)message["id"] ?? "";
                var peer = (string?)message["peer"] ?? "";
                var files = ReadStrings(message["files"]);
                await OnSendAsync(id, peer, files, ct).ConfigureAwait(false);
                return true;
            }

            case "send_urls":
            {
                var id = (string?)message["id"] ?? "";
                var peer = (string?)message["peer"] ?? "";
                var urls = ReadStrings(message["urls"]);
                await OnSendUrlsAsync(id, peer, urls, ct).ConfigureAwait(false);
                return true;
            }

            case "answer":
                await OnAnswerAsync((string?)message["id"] ?? "", (bool?)message["accept"] ?? false, ct).ConfigureAwait(false);
                return true;

            case "cancel":
                await OnCancelAsync((string?)message["id"] ?? "", ct).ConfigureAwait(false);
                return true;

            case "network":
                Address = (string?)message["address"] ?? "";
                Prefix = (int?)message["prefix"] ?? 0;
                await OnNetworkAsync(Address, Prefix, ct).ConfigureAwait(false);
                return true;

            case "radio_yield":
                RadioYield = (bool?)message["on"] ?? false;
                await OnRadioYieldAsync(RadioYield, ct).ConfigureAwait(false);
                return true;

            case "service_state":
                ServiceState = ServiceStateSnapshot.FromMessage(message);
                await OnServiceStateAsync(ServiceState, ct).ConfigureAwait(false);
                return true;

            case "quit":
                await OnQuitAsync(ct).ConfigureAwait(false);
                return false;

            default:
                await OnHostEventAsync(message, ct).ConfigureAwait(false);
                return true;
        }
    }

    static IReadOnlyList<string> ReadStrings(JsonNode? node)
    {
        if (node is not JsonArray arr) return [];
        var list = new List<string>(arr.Count);
        foreach (var item in arr)
            if (item is JsonValue jv && jv.TryGetValue<string>(out var s))
                list.Add(s);
        return list;
    }

    // -------------------------------------------------------- Protocol writers

    protected void SendJson(JsonObject payload)
    {
        var json = payload.ToJsonString();
        lock (_writeLock)
        {
            _writer?.WriteLine(json);
            _writer?.Flush();
        }
    }

    protected void Log(string message)
    {
        lock (_writeLock)
        {
            _error?.WriteLine(message);
            _error?.Flush();
        }
    }

    protected void EmitPeer(string peerId, string name, string? model = null)
    {
        var o = new JsonObject { ["event"] = "peer", ["id"] = peerId, ["name"] = name };
        if (!string.IsNullOrEmpty(model)) o["model"] = model;
        SendJson(o);
    }

    protected void EmitPeerGone(string peerId) =>
        SendJson(new JsonObject { ["event"] = "peer_gone", ["id"] = peerId });

    protected void EmitAsked(string requestId, string sender, IEnumerable<string>? files = null, long? totalBytes = null)
    {
        var o = new JsonObject { ["event"] = "asked", ["id"] = requestId, ["sender"] = sender };
        if (files is not null)
            o["files"] = new JsonArray(files.Select(f => (JsonNode?)JsonValue.Create(f)).ToArray());
        if (totalBytes.HasValue) o["bytes"] = totalBytes.Value;
        SendJson(o);
    }

    protected void EmitIncoming(string requestId, long received, long total) =>
        SendJson(new JsonObject { ["event"] = "incoming", ["id"] = requestId, ["received"] = received, ["total"] = total });

    protected void EmitStored(string requestId, IEnumerable<string> files) =>
        SendJson(new JsonObject
        {
            ["event"] = "stored",
            ["id"] = requestId,
            ["files"] = new JsonArray(files.Select(f => (JsonNode?)JsonValue.Create(f)).ToArray()),
        });

    protected void EmitLost(string requestId, string reason = "cancelled") =>
        SendJson(new JsonObject { ["event"] = "lost", ["id"] = requestId, ["reason"] = reason });

    protected void EmitSend(string sendId, string state, long? sent = null, long? total = null, string? reason = null)
    {
        var o = new JsonObject { ["event"] = "send", ["id"] = sendId, ["state"] = state };
        if (sent.HasValue) o["sent"] = sent.Value;
        if (total.HasValue) o["total"] = total.Value;
        if (!string.IsNullOrEmpty(reason)) o["reason"] = reason;
        SendJson(o);
    }

    // --------------------------------------------------------------- Host RPCs

    protected async Task<JsonObject> CallAsync(string name, JsonObject? args = null, CancellationToken ct = default)
    {
        long seq = Interlocked.Increment(ref _nextSeq);
        var tcs = new TaskCompletionSource<JsonObject>(TaskCreationOptions.RunContinuationsAsynchronously);
        _pending[seq] = tcs;
        using var reg = ct.Register(() =>
        {
            if (_pending.TryRemove(seq, out var pending)) pending.TrySetCanceled(ct);
        });
        var req = args is not null ? (JsonObject)args.DeepClone() : new JsonObject();
        req["call"] = name;
        req["seq"] = seq;
        SendJson(req);
        var reply = await tcs.Task.ConfigureAwait(false);
        if ((bool?)reply["ok"] != true)
            throw new PluginRpcException((string?)reply["error"] ?? "rpc failed");
        return reply;
    }

    protected Task<JsonObject> NotifyAsync(string title, string text = "", CancellationToken ct = default) =>
        CallAsync("notify", new JsonObject { ["title"] = title, ["text"] = text }, ct);

    protected Task<JsonObject> OpenUrlAsync(string url, CancellationToken ct = default) =>
        CallAsync("open_url", new JsonObject { ["url"] = url }, ct);

    protected Task<JsonObject> SetClipboardAsync(string text, CancellationToken ct = default) =>
        CallAsync("clipboard", new JsonObject { ["text"] = text }, ct);

    protected async Task<string> ReadClipboardAsync(CancellationToken ct = default)
    {
        var reply = await CallAsync("read_clipboard", null, ct).ConfigureAwait(false);
        return (string?)reply["text"] ?? "";
    }

    // ------------------------------------------------------- Overridable hooks

    protected virtual Task OnConfigAsync(JsonObject values, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnLookAsync(bool on, CancellationToken ct) => Task.CompletedTask;

    protected virtual Task OnSendAsync(string sendId, string peer, IReadOnlyList<string> files, CancellationToken ct)
    {
        EmitSend(sendId, "failed", reason: "send not implemented");
        return Task.CompletedTask;
    }

    protected virtual Task OnSendUrlsAsync(string sendId, string peer, IReadOnlyList<string> urls, CancellationToken ct)
    {
        EmitSend(sendId, "failed", reason: "send_urls not implemented");
        return Task.CompletedTask;
    }

    protected virtual Task OnAnswerAsync(string requestId, bool accept, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnCancelAsync(string transferId, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnNetworkAsync(string address, int prefix, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnRadioYieldAsync(bool on, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnServiceStateAsync(ServiceStateSnapshot state, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnHostEventAsync(JsonObject message, CancellationToken ct) => Task.CompletedTask;
    protected virtual Task OnQuitAsync(CancellationToken ct) => Task.CompletedTask;
}
