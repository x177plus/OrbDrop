<#
.SYNOPSIS
  OrbDrop 资源占用采样（Windows）。兼容原有空闲基线用法，并扩展可重复的隔离场景。

.DESCRIPTION
  默认 -Scenario idle：临时空数据目录 + autoStart=false + 临时假 BC 路径，设置
  ORBDROP_ALLOW_MULTI=1 / ORBDROP_MEASURE_MODE=1；按启动期、预热期（也采样）与稳态期
  （按 -Seconds 实际窗口）分别记录，稳态采样默认 12 秒。输出字段保持兼容。

  新增场景（全部使用临时数据目录与临时业务文件，结束即清理；不会读写真实 OrbDrop 数据）：
    idle        空白数据目录、无共享项/会话/长连接的常驻基线
    tree        万级目录树共享 + 逐目录 /tree 扫描（默认 100 目录 × 100 文件，扫描 3 轮）
    chat        大量一对一会话，每会话 500 条消息（默认 120 会话 × 500 条）
    transfer    本机共享项多文件并发流式下载（经 /s/ 免配对链接；默认 8 文件 × 16 MiB × 2 轮）
    connections 指定数量的回环 WebSocket 长连接（默认 32 条，模拟多对端同时在线）
    attach      只采样一个已经运行的进程（-AttachPid），用于人工执行完整双端推送等无法自动驱动的场景
    all         依次运行 idle/tree/chat/transfer/connections

  输出默认为 JSON（字段与旧版兼容，另加 peak*、details 与 details.phases 分阶段统计）；
  -OutputFormat Table 输出汇总表。
  可用 -OutputPath 同时写入 JSON 文件，便于按日期/环境归档对比。

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario tree -OutputFormat Table
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/measure-resource.ps1 -Scenario attach -AttachPid 12345 -Seconds 30
#>
param(
  [string]$Exe = "src-tauri/target/release/orbdrop.exe",
  [int]$Seconds = 12,
  [int]$WarmupSeconds = 5,
  [ValidateSet("idle", "tree", "chat", "transfer", "connections", "attach", "all")]
  [string]$Scenario = "idle",
  [int]$TreeDirs = 100,
  [int]$TreeFilesPerDir = 100,
  [int]$TreeRounds = 3,
  [int]$ConvoCount = 120,
  [int]$MessagesPerConvo = 500,
  [int]$TransferFiles = 8,
  [int]$TransferFileMb = 16,
  [int]$TransferRounds = 2,
  [int]$Connections = 32,
  [Alias("Pid")]
  [int]$AttachPid = 0,
  [ValidateSet("Json", "Table")]
  [string]$OutputFormat = "Json",
  [string]$OutputPath = "",
  [switch]$Help
)

$ErrorActionPreference = "Stop"

$script:MeasureCapabilityMarker = "orbdrop-measure-capability-v2"
# 仅用于回归验证稳态掉线判定：>0 时在稳态开始后的指定毫秒中止一条连接（不公开为参数）。
$script:TestConnectionDropMs = 0
if ($env:ORBDROP_MEASURE_TEST_DROP_CONNECTION_MS) {
  $parsedDropMs = 0
  if ([int]::TryParse([string]$env:ORBDROP_MEASURE_TEST_DROP_CONNECTION_MS, [ref]$parsedDropMs) -and $parsedDropMs -gt 0) {
    $script:TestConnectionDropMs = $parsedDropMs
  }
}

if ($Help) {
  Write-Output @"
OrbDrop 资源采样脚本（scripts/measure-resource.ps1）

参数：
  -Exe <path>               桌面 exe 路径，默认 src-tauri/target/release/orbdrop.exe（attach 不使用）
  -Scenario <name>          idle | tree | chat | transfer | connections | attach | all（默认 idle）
  -Seconds <n>              稳态采样秒数，必须 >= 1（默认 12；按实际稳态窗口计时）
  -WarmupSeconds <n>        预热秒数，必须 >= 0（默认 5；预热期也采样并单列峰值）
  -TreeDirs <n>             tree：子目录数（默认 100）
  -TreeFilesPerDir <n>      tree：每个子目录文件数（默认 100）
  -TreeRounds <n>           tree：整棵树的 /tree 扫描轮数（默认 3）
  -ConvoCount <n>           chat：会话数（默认 120）
  -MessagesPerConvo <n>     chat：每会话消息数（默认 500）
  -TransferFiles <n>        transfer：并发下载文件数（默认 8）
  -TransferFileMb <n>       transfer：单文件大小 MiB（默认 16）
  -TransferRounds <n>       transfer：下载轮数（默认 2）
  -Connections <n>          connections：回环 WS 长连接数（默认 32，上限 48）
  -AttachPid <pid>          attach：要采样的已运行进程 PID（别名 -Pid）
  -OutputFormat <fmt>       Json（默认，兼容旧版）| Table
  -OutputPath <path>        额外把完整 JSON 写入文件（可选）
  -Help                     显示本帮助并退出

说明：
  idle/tree/chat/transfer/connections 全部使用 %TEMP%\orbdrop-measure-* 隔离数据目录，
  写入 autoStart=false 与临时“便携版”假 BC 路径，并设置 ORBDROP_MEASURE_MODE=1：
  服务仅监听 127.0.0.1、不写系统自启动项、不碰真实 Beyond Compare 配置、不注册 CFAPI
  镜像同步根与系统全局快捷键、不清理普通 %TEMP%\orbdrop-paste、不启动自动更新/局域网
  发现等后台网络任务。启动前校验 exe 测量能力标记，启动后统一核验 measure-state.json
  （测量模式、实例标识、127.0.0.1 监听）与实际 TCP 监听仅回环；不兼容 exe 会尽早失败。
  connections 场景持续核验稳态存活连接数，任一连接掉线即判失败（非零退出）。
  结束后尝试温和关闭自己启动的进程（超时再终止）并删除该临时目录；不读写用户真实
  OrbDrop 数据，不删除用户文件。
  attach 不启动/不终止任何进程，仅采样指定 PID，跳过 -Exe 解析与网络辅助初始化。
  完整双端推送等无法自动驱动的场景使用 attach，操作步骤见 docs/resource-baseline.md。
"@
  exit 0
}

function ConvertTo-TomlString {
  param([string]$Value)
  $escaped = $Value.Replace('\', '\\').Replace('"', '\"')
  return '"' + $escaped + '"'
}

function Get-FreePort {
  $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
  $listener.Start()
  try {
    $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
  } finally {
    $listener.Stop()
  }
  if ($port -gt 65000) { return Get-FreePort }
  return $port
}

function Initialize-MeasureHelper {
  if ($script:MeasureHelperLoaded) { return }
  $code = @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.WebSockets;
using System.Threading;
using System.Threading.Tasks;

namespace OrbDropMeasure
{
    public sealed class WorkloadResult
    {
        public long TotalBytes;
        public double ElapsedMs;
        public WorkloadResult(long totalBytes, double elapsedMs)
        {
            TotalBytes = totalBytes;
            ElapsedMs = elapsedMs;
        }
    }

    public static class HttpHelper
    {
        private static readonly HttpClient Client = CreateClient();

        private static HttpClient CreateClient()
        {
            var handler = new HttpClientHandler();
            handler.UseProxy = false;
            var client = new HttpClient(handler);
            client.Timeout = TimeSpan.FromMinutes(10);
            return client;
        }

        public static string GetString(string url, int timeoutMs)
        {
            try
            {
                using (var cts = new CancellationTokenSource(timeoutMs))
                using (var resp = Client.GetAsync(url, HttpCompletionOption.ResponseContentRead, cts.Token).GetAwaiter().GetResult())
                {
                    if (!resp.IsSuccessStatusCode) return null;
                    return resp.Content.ReadAsStringAsync().GetAwaiter().GetResult();
                }
            }
            catch { return null; }
        }

        public static async Task<WorkloadResult> GetMany(string[] urls, int rounds, int parallelism)
        {
            var sw = Stopwatch.StartNew();
            long totalBytes = 0;
            using (var gate = new SemaphoreSlim(Math.Max(1, parallelism)))
            {
                for (int r = 0; r < Math.Max(1, rounds); r++)
                {
                    var tasks = new List<Task<long>>();
                    foreach (var url in urls)
                    {
                        var captured = url;
                        tasks.Add(Task.Run(async () =>
                        {
                            await gate.WaitAsync().ConfigureAwait(false);
                            try
                            {
                                using (var resp = await Client.GetAsync(captured, HttpCompletionOption.ResponseContentRead).ConfigureAwait(false))
                                {
                                    if (!resp.IsSuccessStatusCode)
                                        throw new Exception("HTTP " + (int)resp.StatusCode + " for " + captured);
                                    var bytes = await resp.Content.ReadAsByteArrayAsync().ConfigureAwait(false);
                                    return (long)bytes.Length;
                                }
                            }
                            finally { gate.Release(); }
                        }));
                    }
                    var results = await Task.WhenAll(tasks).ConfigureAwait(false);
                    foreach (var value in results) totalBytes += value;
                }
            }
            sw.Stop();
            return new WorkloadResult(totalBytes, sw.Elapsed.TotalMilliseconds);
        }

        public static async Task<WorkloadResult> DownloadAll(string[] urls, int rounds)
        {
            var sw = Stopwatch.StartNew();
            long totalBytes = 0;
            for (int r = 0; r < Math.Max(1, rounds); r++)
            {
                var tasks = new List<Task<long>>();
                foreach (var url in urls) tasks.Add(DownloadOne(url));
                var results = await Task.WhenAll(tasks).ConfigureAwait(false);
                foreach (var value in results) totalBytes += value;
            }
            sw.Stop();
            return new WorkloadResult(totalBytes, sw.Elapsed.TotalMilliseconds);
        }

        private static async Task<long> DownloadOne(string url)
        {
            using (var resp = await Client.GetAsync(url, HttpCompletionOption.ResponseHeadersRead).ConfigureAwait(false))
            {
                resp.EnsureSuccessStatusCode();
                using (var stream = await resp.Content.ReadAsStreamAsync().ConfigureAwait(false))
                {
                    var buffer = new byte[65536];
                    long total = 0;
                    int read;
                    while ((read = await stream.ReadAsync(buffer, 0, buffer.Length).ConfigureAwait(false)) > 0)
                        total += read;
                    return total;
                }
            }
        }
    }

    public static class MeasureProbe
    {
        public static bool ContainsAscii(string path, string marker)
        {
            byte[] data = File.ReadAllBytes(path);
            byte[] pattern = System.Text.Encoding.ASCII.GetBytes(marker);
            if (pattern.Length == 0) return true;
            int limit = data.Length - pattern.Length;
            for (int i = 0; i <= limit; i++)
            {
                if (data[i] != pattern[0]) continue;
                int j = 1;
                while (j < pattern.Length && data[i + j] == pattern[j]) j++;
                if (j == pattern.Length) return true;
            }
            return false;
        }

        public static string[] GetTcpListeners(int port)
        {
            var result = new List<string>();
            foreach (var ep in IPGlobalProperties.GetIPGlobalProperties().GetActiveTcpListeners())
            {
                if (ep.Port == port) result.Add(ep.Address.ToString());
            }
            return result.ToArray();
        }
    }

    public sealed class WsStats
    {
        public int Opened;
        public int Live;
        public int MinLive;
        public int Abnormal;
        public int NormalClosed;
        public int ForcedAborted;
    }

    public sealed class WsCloseResult
    {
        public int Closed;
        public int NormalClosed;
        public int ForcedAborted;
        public int AbnormalClosed;
        public int StillLive;
    }

    public static class WsHold
    {
        private sealed class Entry
        {
            public ClientWebSocket Socket;
            public Task ReceiveTask;
            public bool Closing;
            public bool Closed;
        }

        private static readonly List<Entry> Entries = new List<Entry>();
        private static readonly object Gate = new object();
        private static int _opened;
        private static int _live;
        private static int _minLive;
        private static int _abnormal;
        private static int _normalClosed;
        private static int _forcedAborted;

        public static void Reset()
        {
            lock (Gate)
            {
                Entries.Clear();
                _opened = 0;
                _live = 0;
                _minLive = 0;
                _abnormal = 0;
                _normalClosed = 0;
                _forcedAborted = 0;
            }
        }

        public static async Task<int> OpenAll(string[] urls)
        {
            var tasks = new List<Task>();
            foreach (var url in urls) tasks.Add(OpenOne(url));
            await Task.WhenAll(tasks).ConfigureAwait(false);
            lock (Gate)
            {
                _minLive = _live;
                return _live;
            }
        }

        private static async Task OpenOne(string url)
        {
            var ws = new ClientWebSocket();
            await ws.ConnectAsync(new Uri(url), CancellationToken.None).ConfigureAwait(false);
            var entry = new Entry();
            entry.Socket = ws;
            lock (Gate)
            {
                Entries.Add(entry);
                _opened++;
                _live++;
            }
            entry.ReceiveTask = Task.Run(async () =>
            {
                var buffer = new byte[8192];
                try
                {
                    while (ws.State == WebSocketState.Open || ws.State == WebSocketState.CloseSent)
                    {
                        var result = await ws.ReceiveAsync(new ArraySegment<byte>(buffer), CancellationToken.None).ConfigureAwait(false);
                        if (result.MessageType == WebSocketMessageType.Close) break;
                    }
                }
                catch { }
                MarkReceiveEnded(entry);
            });
        }

        private static void MarkReceiveEnded(Entry entry)
        {
            lock (Gate)
            {
                if (entry.Closed) return;
                // CloseAll 正在收尾：由它区分正常关闭与强制中止，不计入稳态异常掉线。
                if (entry.Closing) return;
                entry.Closed = true;
                if (_live > 0) _live--;
                _abnormal++;
                if (_live < _minLive) _minLive = _live;
                if (_minLive < 0) _minLive = 0;
            }
        }

        public static void ResetMinLive()
        {
            lock (Gate) _minLive = _live;
        }

        public static WsStats GetStats()
        {
            lock (Gate)
            {
                var stats = new WsStats();
                stats.Opened = _opened;
                stats.Live = _live;
                stats.MinLive = _minLive;
                stats.Abnormal = _abnormal;
                stats.NormalClosed = _normalClosed;
                stats.ForcedAborted = _forcedAborted;
                return stats;
            }
        }

        // 仅用于回归验证稳态掉线判定：中止一条在线连接（未标记本地正常关闭）。
        public static int AbortOne()
        {
            Entry target = null;
            lock (Gate)
            {
                foreach (var entry in Entries)
                {
                    if (!entry.Closed && !entry.Closing) { target = entry; break; }
                }
            }
            if (target == null) return 0;
            try { target.Socket.Abort(); } catch { }
            return 1;
        }

        public static WsCloseResult CloseAll()
        {
            List<Entry> copy;
            lock (Gate)
            {
                copy = new List<Entry>(Entries);
                foreach (var entry in copy) entry.Closing = true;
            }
            var result = new WsCloseResult();
            foreach (var entry in copy)
            {
                bool alreadyClosed;
                lock (Gate) alreadyClosed = entry.Closed;
                if (alreadyClosed) continue;
                var ws = entry.Socket;
                bool closeSent = false;
                try
                {
                    if (ws.State == WebSocketState.Open)
                    {
                        using (var cts = new CancellationTokenSource(400))
                        {
                            var close = ws.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "done", cts.Token);
                            try { closeSent = close.Wait(400); } catch { }
                        }
                    }
                    else if (ws.State == WebSocketState.Closed || ws.State == WebSocketState.CloseSent)
                    {
                        closeSent = true;
                    }
                }
                catch { }
                try
                {
                    if (entry.ReceiveTask != null) entry.ReceiveTask.Wait(400);
                }
                catch { }
                bool graceful = false;
                if (closeSent)
                {
                    try { graceful = ws.State != WebSocketState.Open; } catch { }
                }
                if (graceful)
                {
                    bool counted = false;
                    lock (Gate)
                    {
                        if (!entry.Closed)
                        {
                            entry.Closed = true;
                            if (_live > 0) _live--;
                            _normalClosed++;
                            counted = true;
                        }
                    }
                    if (counted) result.NormalClosed++;
                }
                else
                {
                    try { ws.Abort(); } catch { }
                    try { ws.Dispose(); } catch { }
                    bool counted = false;
                    lock (Gate)
                    {
                        if (!entry.Closed)
                        {
                            entry.Closed = true;
                            if (_live > 0) _live--;
                            _forcedAborted++;
                            counted = true;
                        }
                    }
                    if (counted) result.ForcedAborted++;
                }
            }
            lock (Gate)
            {
                result.AbnormalClosed += _abnormal;
                result.Closed = result.NormalClosed + result.ForcedAborted;
                result.StillLive = _live;
            }
            return result;
        }
    }
}
'@
  if ($PSVersionTable.PSEdition -eq 'Desktop') {
    Add-Type -TypeDefinition $code -Language CSharp -ReferencedAssemblies @('System.Net.Http')
  } else {
    Add-Type -TypeDefinition $code -Language CSharp
  }
  $script:MeasureHelperLoaded = $true
}

$script:OrigDataDir = $env:ORBDROP_DATA_DIR
$script:OrigAllowMulti = $env:ORBDROP_ALLOW_MULTI
$script:OrigMeasureMode = $env:ORBDROP_MEASURE_MODE

function Restore-MeasureEnv {
  if ($null -eq $script:OrigDataDir) { Remove-Item Env:ORBDROP_DATA_DIR -ErrorAction SilentlyContinue }
  else { $env:ORBDROP_DATA_DIR = $script:OrigDataDir }
  if ($null -eq $script:OrigAllowMulti) { Remove-Item Env:ORBDROP_ALLOW_MULTI -ErrorAction SilentlyContinue }
  else { $env:ORBDROP_ALLOW_MULTI = $script:OrigAllowMulti }
  if ($null -eq $script:OrigMeasureMode) { Remove-Item Env:ORBDROP_MEASURE_MODE -ErrorAction SilentlyContinue }
  else { $env:ORBDROP_MEASURE_MODE = $script:OrigMeasureMode }
}

function New-TempRoot {
  $root = Join-Path ([IO.Path]::GetTempPath()) ("orbdrop-measure-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $root | Out-Null
  return $root
}

function Remove-TempRoot {
  param([string]$Root)
  if (-not $Root) { return }
  for ($attempt = 0; $attempt -lt 4; $attempt++) {
    try {
      if (Test-Path -LiteralPath $Root) {
        Remove-Item -LiteralPath $Root -Recurse -Force -ErrorAction Stop
      }
      return
    } catch {
      Start-Sleep -Milliseconds 300
    }
  }
}

function New-RandomHex {
  param([int]$Bytes = 16)
  $buf = New-Object byte[] $Bytes
  $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
  try { $rng.GetBytes($buf) } finally { $rng.Dispose() }
  return ([BitConverter]::ToString($buf) -replace '-', '').ToLowerInvariant()
}

function New-FakeBcExe {
  param([string]$Root)
  $bcDir = Join-Path $Root "fake-bc"
  New-Item -ItemType Directory -Path $bcDir -Force | Out-Null
  $utf8 = New-Object System.Text.UTF8Encoding($false)
  [IO.File]::WriteAllText((Join-Path $bcDir "BCompare.exe"), "stub", $utf8)
  [IO.File]::WriteAllText((Join-Path $bcDir "BCState.xml"), "<BCState/>", $utf8)
  return (Join-Path $bcDir "BCompare.exe")
}

function Assert-IntRange {
  param([string]$Name, [int]$Value, [int]$Min, [int]$Max = [int]::MaxValue)
  if ($Value -lt $Min -or $Value -gt $Max) {
    if ($Max -eq [int]::MaxValue) { throw "$Name 必须 >= $Min（当前 $Value）" }
    throw "$Name 必须在 $Min..$Max 之间（当前 $Value）"
  }
}

function Assert-ScenarioParameters {
  param([string]$ScenarioName)
  Assert-IntRange "-Seconds" $Seconds 1
  Assert-IntRange "-WarmupSeconds" $WarmupSeconds 0
  switch ($ScenarioName) {
    "tree" {
      Assert-IntRange "-TreeDirs" $TreeDirs 1
      Assert-IntRange "-TreeFilesPerDir" $TreeFilesPerDir 1
      Assert-IntRange "-TreeRounds" $TreeRounds 1
    }
    "chat" {
      Assert-IntRange "-ConvoCount" $ConvoCount 1
      Assert-IntRange "-MessagesPerConvo" $MessagesPerConvo 1
    }
    "transfer" {
      Assert-IntRange "-TransferFiles" $TransferFiles 1
      Assert-IntRange "-TransferFileMb" $TransferFileMb 1
      Assert-IntRange "-TransferRounds" $TransferRounds 1
    }
    "connections" {
      Assert-IntRange "-Connections" $Connections 1 48
    }
    "attach" {
      Assert-IntRange "-AttachPid" $AttachPid 1
    }
    "all" {
      Assert-IntRange "-TreeDirs" $TreeDirs 1
      Assert-IntRange "-TreeFilesPerDir" $TreeFilesPerDir 1
      Assert-IntRange "-TreeRounds" $TreeRounds 1
      Assert-IntRange "-ConvoCount" $ConvoCount 1
      Assert-IntRange "-MessagesPerConvo" $MessagesPerConvo 1
      Assert-IntRange "-TransferFiles" $TransferFiles 1
      Assert-IntRange "-TransferFileMb" $TransferFileMb 1
      Assert-IntRange "-TransferRounds" $TransferRounds 1
      Assert-IntRange "-Connections" $Connections 1 48
    }
  }
}

function Start-IsolatedApp {
  param(
    [string]$ExePath,
    [string]$DataDir,
    [string]$ConfigText = "",
    [string]$VaultText = ""
  )
  New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
  $utf8 = New-Object System.Text.UTF8Encoding($false)
  if ($ConfigText) {
    [IO.File]::WriteAllText((Join-Path $DataDir "config.toml"), $ConfigText, $utf8)
  }
  if ($VaultText) {
    [IO.File]::WriteAllText((Join-Path $DataDir "credentials.dat"), $VaultText, $utf8)
  }
  $env:ORBDROP_DATA_DIR = $DataDir
  $env:ORBDROP_ALLOW_MULTI = "1"
  $env:ORBDROP_MEASURE_MODE = "1"
  $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
  $proc = Start-Process -FilePath $ExePath -PassThru
  return [pscustomobject]@{
    Proc = $proc
    Stopwatch = $stopwatch
    Samples = [System.Collections.Generic.List[object]]::new()
    MeasureStartIndex = 0
    DataDir = $DataDir
    Phase = "startup"
    PhaseStartMs = @{ "startup" = 0.0 }
    PhaseEndMs = @{}
  }
}

function Add-MeasureSample {
  param($Ctx, [int]$Second = 0)
  if (-not $Ctx -or -not $Ctx.Proc) { return $false }
  $proc = Get-Process -Id $Ctx.Proc.Id -ErrorAction SilentlyContinue
  if (-not $proc) { return $false }
  $sample = [pscustomobject]@{
    tMs          = [math]::Round($Ctx.Stopwatch.Elapsed.TotalMilliseconds, 0)
    phase        = $Ctx.Phase
    workingSetMb = [math]::Round($proc.WorkingSet64 / 1MB, 1)
    privateMb    = [math]::Round($proc.PrivateMemorySize64 / 1MB, 1)
    cpuSeconds   = [math]::Round($proc.CPU, 2)
    handles      = $proc.HandleCount
    threads      = $proc.Threads.Count
  }
  if ($Second -gt 0) {
    $sample | Add-Member -NotePropertyName second -NotePropertyValue $Second
  }
  $Ctx.Samples.Add($sample)
  return $true
}

function Wait-AppReady {
  param($Ctx, [int]$BasePort, [string]$ExpectedId, [int]$TimeoutSeconds = 40)
  $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
  $lastSample = [DateTime]::MinValue
  while ((Get-Date) -lt $deadline) {
    if (((Get-Date) - $lastSample).TotalMilliseconds -ge 150) {
      if (-not (Add-MeasureSample -Ctx $Ctx)) { throw "process exited before becoming ready" }
      $lastSample = Get-Date
    }
    for ($port = $BasePort; $port -le ($BasePort + 10); $port++) {
      $raw = [OrbDropMeasure.HttpHelper]::GetString("http://127.0.0.1:$port/pair/info", 400)
      if (-not $raw) { continue }
      $info = $raw | ConvertFrom-Json
      if ($ExpectedId -and $info.id -ne $ExpectedId) {
        throw "seeded config not loaded: expected device id '$ExpectedId', got '$($info.id)' (config.toml 解析失败?)"
      }
      if ($info.port -and [int]$info.port -ne $port) { continue }
      return [pscustomobject]@{ Port = $port; Info = $info }
    }
    Start-Sleep -Milliseconds 100
  }
  throw "app did not become ready on ports $BasePort..$($BasePort + 10) within ${TimeoutSeconds}s"
}

function Assert-MeasureCapability {
  param([string]$ExePath)
  if (-not [OrbDropMeasure.MeasureProbe]::ContainsAscii($ExePath, $script:MeasureCapabilityMarker)) {
    throw "目标 exe 不支持测量模式：未找到能力标记 '$($script:MeasureCapabilityMarker)'（exe 过旧或不是测量构建）: $ExePath"
  }
}

function Wait-MeasureState {
  param(
    [string]$DataDir,
    [string]$ExpectedId,
    [int]$ActualPort,
    [int]$ExpectedPid = 0,
    [int]$ExpectedConversations = -1,
    [int]$ExpectedMessages = -1,
    [int]$ExpectedUnread = -1,
    [int]$TimeoutSeconds = 8
  )
  $statePath = Join-Path $DataDir "measure-state.json"
  $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
  $last = "not found"
  while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $statePath) {
      try {
        $state = Get-Content -LiteralPath $statePath -Raw -ErrorAction Stop | ConvertFrom-Json
        $last = ($state | ConvertTo-Json -Compress -Depth 4)
        $ok = $true
        if ($state.measureMode -ne $true) { $ok = $false }
        if ($state.capability -ne $script:MeasureCapabilityMarker) { $ok = $false }
        if ($state.instanceId -ne $ExpectedId) { $ok = $false }
        if ($state.listenAddress -ne "127.0.0.1") { $ok = $false }
        if ($null -eq $state.port -or [int]$state.port -ne $ActualPort) { $ok = $false }
        if ($ExpectedPid -gt 0 -and [int]$state.pid -ne $ExpectedPid) { $ok = $false }
        if ($ExpectedConversations -ge 0 -and [int]$state.conversations -ne $ExpectedConversations) { $ok = $false }
        if ($ExpectedMessages -ge 0 -and [int]$state.messages -ne $ExpectedMessages) { $ok = $false }
        if ($ExpectedUnread -ge 0 -and [int]$state.unread -ne $ExpectedUnread) { $ok = $false }
        if ($ok) { return $state }
      } catch {
        $last = "unreadable: $($_.Exception.Message)"
      }
    }
    Start-Sleep -Milliseconds 50
  }
  throw "measure-state.json 校验失败（${TimeoutSeconds}s 超时）：需要 measureMode=true、capability=$($script:MeasureCapabilityMarker)、instanceId=$ExpectedId、listenAddress=127.0.0.1、port=$ActualPort；ORBDROP_MEASURE_MODE=1 未生效或 exe 不兼容: $statePath（最后读到: $last）"
}

function Assert-LoopbackListener {
  param([int]$Port, [int]$TimeoutSeconds = 3)
  $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
  $listeners = @()
  while ((Get-Date) -lt $deadline) {
    $listeners = @([OrbDropMeasure.MeasureProbe]::GetTcpListeners($Port))
    if ($listeners.Count -gt 0) { break }
    Start-Sleep -Milliseconds 50
  }
  if ($listeners.Count -eq 0) { throw "未检测到端口 $Port 的 TCP 监听（测量实例可能尚未开始监听）" }
  $nonLoopback = @($listeners | Where-Object { $_ -ne "127.0.0.1" -and $_ -ne "::1" })
  if ($nonLoopback.Count -gt 0) {
    throw "测量实例监听地址不是回环地址（端口 ${Port}）: $($nonLoopback -join ', ')"
  }
  if (@($listeners | Where-Object { $_ -eq "127.0.0.1" }).Count -eq 0) {
    throw "端口 $Port 上未找到 127.0.0.1 监听（实际: $($listeners -join ', ')）"
  }
  return $listeners
}

function Wait-IsolatedReady {
  param(
    $Ctx,
    [int]$BasePort,
    [string]$ExpectedId,
    [int]$ExpectedConversations = -1,
    [int]$ExpectedMessages = -1,
    [int]$ExpectedUnread = -1
  )
  $ready = Wait-AppReady -Ctx $Ctx -BasePort $BasePort -ExpectedId $ExpectedId
  $state = Wait-MeasureState -DataDir $Ctx.DataDir -ExpectedId $ExpectedId -ActualPort $ready.Port -ExpectedPid $Ctx.Proc.Id -ExpectedConversations $ExpectedConversations -ExpectedMessages $ExpectedMessages -ExpectedUnread $ExpectedUnread
  $listeners = Assert-LoopbackListener -Port $ready.Port
  return [pscustomobject]@{
    Port = $ready.Port
    Info = $ready.Info
    MeasureState = $state
    Listeners = $listeners
  }
}

function Wait-TaskWithSampling {
  param($Ctx, $Task, [int]$IntervalMs = 120, [int]$TimeoutSeconds = 180)
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while (-not $Task.IsCompleted -and $sw.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
    [void](Add-MeasureSample -Ctx $Ctx)
    $remainingMs = [math]::Max(0.0, ($TimeoutSeconds - $sw.Elapsed.TotalSeconds) * 1000.0)
    $waitMs = [int][math]::Min([double]$IntervalMs, $remainingMs)
    if ($waitMs -lt 1) { $waitMs = 1 }
    try { [void]$Task.Wait($waitMs) } catch { break }
  }
  [void](Add-MeasureSample -Ctx $Ctx)
  if (-not $Task.IsCompleted) { throw "workload timed out after ${TimeoutSeconds}s" }
  return $Task.GetAwaiter().GetResult()
}

function Stop-MeasurePhase {
  param($Ctx)
  if ($Ctx.Phase -and -not $Ctx.PhaseEndMs.ContainsKey($Ctx.Phase)) {
    $Ctx.PhaseEndMs[$Ctx.Phase] = [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds
  }
}

function Start-MeasurePhase {
  param($Ctx, [string]$Name)
  Stop-MeasurePhase -Ctx $Ctx
  $Ctx.Phase = $Name
  $Ctx.PhaseStartMs[$Name] = [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds
  if ($Ctx.PhaseEndMs.ContainsKey($Name)) { $Ctx.PhaseEndMs.Remove($Name) }
}

function Invoke-PollSampling {
  param($Ctx, [double]$DurationSeconds, [int]$IntervalMs = 250, [string]$ExitedMessage = "process exited during sampling")
  $endMs = [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds + [math]::Max(0.0, $DurationSeconds * 1000.0)
  while ($true) {
    if (-not (Add-MeasureSample -Ctx $Ctx)) { throw $ExitedMessage }
    $remaining = $endMs - [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds
    if ($remaining -le 0) { break }
    $sleepMs = [int][math]::Min([double]$IntervalMs, $remaining)
    if ($sleepMs -lt 1) { $sleepMs = 1 }
    Start-Sleep -Milliseconds $sleepMs
  }
}

function Invoke-PerSecondSampling {
  param($Ctx, [int]$Seconds, [string]$ExitedMessage = "process exited during sampling")
  $startMs = [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds
  for ($i = 1; $i -le $Seconds; $i++) {
    $targetMs = $startMs + ($i * 1000.0)
    $remaining = $targetMs - [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds
    if ($remaining -gt 0) { Start-Sleep -Milliseconds ([int][math]::Round($remaining)) }
    if (-not (Add-MeasureSample -Ctx $Ctx -Second $i)) { throw $ExitedMessage }
  }
}

function Get-PhaseSummaries {
  param($Ctx)
  $out = [ordered]@{}
  foreach ($name in @("startup", "warmup", "load", "steady")) {
    if (-not $Ctx.PhaseStartMs.ContainsKey($name)) { continue }
    $startMs = [double]$Ctx.PhaseStartMs[$name]
    $endMs = if ($Ctx.PhaseEndMs.ContainsKey($name)) { [double]$Ctx.PhaseEndMs[$name] } else { [double]$Ctx.Stopwatch.Elapsed.TotalMilliseconds }
    $phaseSamples = @($Ctx.Samples | Where-Object { $_.phase -eq $name })
    $peakWs = $null
    $peakPriv = $null
    $peakThreads = $null
    $peakHandles = $null
    $cpuFirst = $null
    $cpuLast = $null
    foreach ($s in $phaseSamples) {
      if ($null -eq $peakWs -or $s.workingSetMb -gt $peakWs) { $peakWs = $s.workingSetMb }
      if ($null -eq $peakPriv -or $s.privateMb -gt $peakPriv) { $peakPriv = $s.privateMb }
      if ($null -eq $peakThreads -or $s.threads -gt $peakThreads) { $peakThreads = $s.threads }
      if ($null -eq $peakHandles -or $s.handles -gt $peakHandles) { $peakHandles = $s.handles }
      if ($null -eq $cpuFirst) { $cpuFirst = $s.cpuSeconds }
      $cpuLast = $s.cpuSeconds
    }
    $durationMs = [math]::Round([math]::Max(0.0, $endMs - $startMs), 0)
    $cpuDelta = $null
    $avgCpuPercent = $null
    if ($null -ne $cpuFirst -and $null -ne $cpuLast) {
      $cpuDelta = [math]::Round([math]::Max(0.0, [double]$cpuLast - [double]$cpuFirst), 2)
      if ($phaseSamples.Count -ge 2 -and $durationMs -gt 0) {
        $avgCpuPercent = [math]::Round((($cpuDelta / ($durationMs / 1000.0)) * 100.0), 1)
      }
    }
    $out[$name] = [pscustomobject]@{
      startMs            = [math]::Round($startMs, 0)
      endMs              = [math]::Round($endMs, 0)
      durationMs         = $durationMs
      samples            = $phaseSamples.Count
      peakWorkingSetMb   = $peakWs
      peakPrivateMb      = $peakPriv
      peakThreads        = $peakThreads
      peakHandles        = $peakHandles
      cpuSecondsStart    = $cpuFirst
      cpuSecondsLast     = $cpuLast
      cpuSecondsDelta    = $cpuDelta
      avgCpuPercent      = $avgCpuPercent
    }
  }
  return $out
}

function Get-Summary {
  param($Ctx, [string]$ScenarioName, $Details)
  $all = $Ctx.Samples
  if ($all.Count -eq 0) { throw "process exited before sampling" }
  $measured = @()
  if ($Ctx.MeasureStartIndex -lt $all.Count) {
    $measured = @($all | Select-Object -Skip $Ctx.MeasureStartIndex)
  }
  if ($measured.Count -eq 0) { $measured = @($all) }
  $avg = {
    param($items, $prop)
    [math]::Round((($items | Measure-Object -Property $prop -Average).Average), 1)
  }
  $max = {
    param($items, $prop)
    [math]::Round((($items | Measure-Object -Property $prop -Maximum).Maximum), 1)
  }
  $maxInt = {
    param($items, $prop)
    [int](($items | Measure-Object -Property $prop -Maximum).Maximum)
  }
  $lastCpu = [math]::Round($all[$all.Count - 1].cpuSeconds, 2)
  $phases = Get-PhaseSummaries -Ctx $Ctx
  $warmupActual = 0.0
  if ($phases.Contains("warmup")) {
    $warmupActual = [math]::Round(([double]$phases["warmup"].durationMs) / 1000.0, 2)
  }
  $measureActual = 0.0
  if ($phases.Contains("steady")) {
    $measureActual = [math]::Round(([double]$phases["steady"].durationMs) / 1000.0, 2)
  }
  if ($Details) {
    $Details | Add-Member -NotePropertyName phases -NotePropertyValue $phases -Force
  }
  return [pscustomobject]@{
    scenario         = $ScenarioName
    exe              = $script:ExePath
    warmupSeconds    = $warmupActual
    measureSeconds   = $measureActual
    samples          = $measured.Count
    samplesTotal     = $all.Count
    workingSetAvgMb  = & $avg $measured "workingSetMb"
    workingSetMaxMb  = & $max $all "workingSetMb"
    peakWorkingSetMb = & $max $all "workingSetMb"
    privateAvgMb     = & $avg $measured "privateMb"
    privateMaxMb     = & $max $all "privateMb"
    peakPrivateMb    = & $max $all "privateMb"
    handlesAvg       = & $avg $measured "handles"
    handlesMax       = & $maxInt $all "handles"
    peakHandles      = & $maxInt $all "handles"
    threadsAvg       = & $avg $measured "threads"
    threadsMax       = & $maxInt $all "threads"
    peakThreads      = & $maxInt $all "threads"
    cpuSecondsTotal  = $lastCpu
    cpuPercentBasis  = "100% = one full CPU core (multi-core can exceed 100%); phase avgCpuPercent = cpuSecondsDelta / actual phase duration"
    durationMs       = [math]::Round($Ctx.Stopwatch.Elapsed.TotalMilliseconds, 0)
    details          = $Details
  }
}

function Stop-IsolatedApp {
  param($Ctx)
  if ($Ctx -and $Ctx.Proc) {
    try {
      $proc = Get-Process -Id $Ctx.Proc.Id -ErrorAction SilentlyContinue
      if ($proc -and -not $proc.HasExited) {
        # 先尝试温和关闭主窗口；测量模式本身不注册持久状态，关不掉再强制终止。
        $requested = $false
        try {
          if ($proc.MainWindowHandle -ne [IntPtr]::Zero) {
            $requested = $proc.CloseMainWindow()
          }
        } catch { }
        if ($requested) {
          try { Wait-Process -Id $Ctx.Proc.Id -Timeout 2 -ErrorAction SilentlyContinue } catch { }
        }
        $remaining = Get-Process -Id $Ctx.Proc.Id -ErrorAction SilentlyContinue
        if ($remaining -and -not $remaining.HasExited) {
          Stop-Process -Id $Ctx.Proc.Id -Force -ErrorAction SilentlyContinue
          Wait-Process -Id $Ctx.Proc.Id -Timeout 5 -ErrorAction SilentlyContinue
        }
      }
    } catch { }
  }
}

function Invoke-Idle {
  $tmp = New-TempRoot
  $dataDir = Join-Path $tmp "data"
  $downloads = Join-Path $tmp "downloads"
  $ctx = $null
  try {
    New-Item -ItemType Directory -Path $downloads -Force | Out-Null
    $bcExe = New-FakeBcExe -Root $tmp
    $port = Get-FreePort
    $config = @"
port = $port
deviceId = "measure-idle"
deviceName = "measure-idle"
language = "zh-CN"
autoStart = false
online = true
downloadDir = $(ConvertTo-TomlString $downloads)
firewallPromptedExe = $(ConvertTo-TomlString $script:ExePath)
bcExePath = $(ConvertTo-TomlString $bcExe)
"@
    $ctx = Start-IsolatedApp -ExePath $script:ExePath -DataDir $dataDir -ConfigText $config
    $ready = Wait-IsolatedReady -Ctx $ctx -BasePort $port -ExpectedId "measure-idle"
    Start-MeasurePhase -Ctx $ctx -Name "warmup"
    if ($WarmupSeconds -gt 0) {
      Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process exited during warmup"
    }
    Start-MeasurePhase -Ctx $ctx -Name "steady"
    $ctx.MeasureStartIndex = $ctx.Samples.Count
    Invoke-PerSecondSampling -Ctx $ctx -Seconds $Seconds
    Stop-MeasurePhase -Ctx $ctx
    return Get-Summary -Ctx $ctx -ScenarioName "idle" -Details ([pscustomobject]@{
      note          = "blank isolated data dir; no shares/chats/connections"
      listenAddress = $ready.MeasureState.listenAddress
    })
  } finally {
    Stop-IsolatedApp -Ctx $ctx
    Restore-MeasureEnv
    Remove-TempRoot -Root $tmp
  }
}

function Invoke-Tree {
  $tmp = New-TempRoot
  $dataDir = Join-Path $tmp "data"
  $shareDir = Join-Path $tmp "tree"
  $downloads = Join-Path $tmp "downloads"
  $ctx = $null
  try {
    New-Item -ItemType Directory -Path $shareDir -Force | Out-Null
    New-Item -ItemType Directory -Path $downloads -Force | Out-Null
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    for ($d = 0; $d -lt $TreeDirs; $d++) {
      $dirPath = Join-Path $shareDir ("dir-{0:D3}" -f $d)
      New-Item -ItemType Directory -Path $dirPath -Force | Out-Null
      for ($f = 0; $f -lt $TreeFilesPerDir; $f++) {
        $filePath = Join-Path $dirPath ("file-{0:D3}.txt" -f $f)
        [IO.File]::WriteAllText($filePath, "orbdrop measure tree placeholder`n", $utf8)
      }
    }
    $shareId = "measure-tree-share"
    $port = Get-FreePort
    $bcExe = New-FakeBcExe -Root $tmp
    $config = @"
port = $port
deviceId = "measure-tree"
deviceName = "measure-tree"
language = "zh-CN"
autoStart = false
online = true
downloadDir = $(ConvertTo-TomlString $downloads)
firewallPromptedExe = $(ConvertTo-TomlString $script:ExePath)
bcExePath = $(ConvertTo-TomlString $bcExe)

[[shares]]
id = $(ConvertTo-TomlString $shareId)
name = "measure-tree"
path = $(ConvertTo-TomlString $shareDir)
createdAt = "2026-12-23T00:00:00Z"
broadcastEnabled = true
includeHidden = false
allowWriteBack = true
"@
    $ctx = Start-IsolatedApp -ExePath $script:ExePath -DataDir $dataDir -ConfigText $config
    $ready = Wait-IsolatedReady -Ctx $ctx -BasePort $port -ExpectedId "measure-tree"
    $actualPort = $ready.Port
    $rootRaw = [OrbDropMeasure.HttpHelper]::GetString("http://127.0.0.1:$actualPort/tree?share=$shareId&path=", 5000)
    if (-not $rootRaw) { throw "tree root request failed (share config not loaded?)" }
    $rootEntries = ($rootRaw | ConvertFrom-Json).entries
    if (@($rootEntries).Count -ne $TreeDirs) {
      throw "tree root returned $(@($rootEntries).Count) entries, expected $TreeDirs"
    }
    $verifiedChild = 0
    if ($TreeDirs -gt 0) {
      $childRaw = [OrbDropMeasure.HttpHelper]::GetString("http://127.0.0.1:$actualPort/tree?share=$shareId&path=dir-000", 5000)
      if (-not $childRaw) { throw "child tree request failed" }
      $verifiedChild = @(($childRaw | ConvertFrom-Json).entries).Count
      if ($verifiedChild -ne $TreeFilesPerDir) {
        throw "tree child returned $verifiedChild entries, expected $TreeFilesPerDir"
      }
    }
    Start-MeasurePhase -Ctx $ctx -Name "warmup"
    if ($WarmupSeconds -gt 0) {
      Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process exited during warmup"
    }
    [void](Add-MeasureSample -Ctx $ctx)
    $requests = New-Object System.Collections.Generic.List[string]
    $requests.Add("http://127.0.0.1:$actualPort/tree?share=$shareId&path=")
    for ($d = 0; $d -lt $TreeDirs; $d++) {
      $relDir = "dir-{0:D3}" -f $d
      $requests.Add("http://127.0.0.1:$actualPort/tree?share=$shareId&path=$relDir")
    }
    Start-MeasurePhase -Ctx $ctx -Name "load"
    $task = [OrbDropMeasure.HttpHelper]::GetMany($requests.ToArray(), $TreeRounds, 4)
    $scanResult = Wait-TaskWithSampling -Ctx $ctx -Task $task -IntervalMs 100 -TimeoutSeconds 180
    $totalBytes = $scanResult.TotalBytes
    $scanMs = [math]::Round($scanResult.ElapsedMs, 0)
    Start-MeasurePhase -Ctx $ctx -Name "steady"
    $ctx.MeasureStartIndex = $ctx.Samples.Count
    Invoke-PollSampling -Ctx $ctx -DurationSeconds $Seconds -IntervalMs 250 -ExitedMessage "process exited during sampling"
    Stop-MeasurePhase -Ctx $ctx
    return Get-Summary -Ctx $ctx -ScenarioName "tree" -Details ([pscustomobject]@{
      directories       = $TreeDirs
      filesPerDirectory = $TreeFilesPerDir
      totalFiles        = $TreeDirs * $TreeFilesPerDir
      rounds            = $TreeRounds
      requests          = $requests.Count * $TreeRounds
      responseBytes     = $totalBytes
      scanMs            = $scanMs
      rootEntries       = @($rootEntries).Count
      childEntries      = $verifiedChild
      listenAddress     = $ready.MeasureState.listenAddress
    })
  } finally {
    Stop-IsolatedApp -Ctx $ctx
    Restore-MeasureEnv
    Remove-TempRoot -Root $tmp
  }
}

function Invoke-Chat {
  $tmp = New-TempRoot
  $dataDir = Join-Path $tmp "data"
  $downloads = Join-Path $tmp "downloads"
  $ctx = $null
  try {
    New-Item -ItemType Directory -Path (Join-Path $dataDir "chat-vault") -Force | Out-Null
    New-Item -ItemType Directory -Path $downloads -Force | Out-Null
    $baseAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() - [int64]($ConvoCount * $MessagesPerConvo * 1000)
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.Append('{"convos":{')
    $jsonText = {
      param($s)
      ($s -replace '\\', '\\' -replace '"', '\"' -replace "`r", '\r' -replace "`n", '\n')
    }
    for ($c = 0; $c -lt $ConvoCount; $c++) {
      if ($c -gt 0) { [void]$sb.Append(',') }
      $peerId = "measure-peer-{0:D3}" -f $c
      $peerIdJson = & $jsonText $peerId
      [void]$sb.Append('"').Append($peerIdJson).Append('":{"messages":[')
      $lastAt = $baseAt
      for ($m = 0; $m -lt $MessagesPerConvo; $m++) {
        if ($m -gt 0) { [void]$sb.Append(',') }
        $id = "$peerId-m{0:D4}" -f $m
        $idJson = & $jsonText $id
        $at = $baseAt + [int64]($c * $MessagesPerConvo * 1000) + [int64]($m * 1000)
        $lastAt = $at
        $text = "measure message $m from conversation $c with some searchable payload 中文搜索样例"
        $textJson = & $jsonText $text
        $fromName = "Measure Peer $c"
        $fromNameJson = & $jsonText $fromName
        [void]$sb.Append('{"id":"').Append($idJson).Append('","fromMe":false,"fromName":"').Append($fromNameJson)
        [void]$sb.Append('","text":"').Append($textJson).Append('","at":').Append($at)
        [void]$sb.Append(',"delivery":"received","targets":[],"batchId":null,"quote":null,"image":false,"name":"","size":0}')
      }
      [void]$sb.Append('],"readAt":').Append($lastAt).Append(',"files":[],"localsendMessages":[],"localsendReadAt":0}')
    }
    [void]$sb.Append('},"batches":[]}')
    $chatPath = Join-Path $dataDir "chat-vault\chat.dat"
    [IO.File]::WriteAllText($chatPath, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))
    $chatBytes = (Get-Item -LiteralPath $chatPath).Length
    $port = Get-FreePort
    $bcExe = New-FakeBcExe -Root $tmp
    $config = @"
port = $port
deviceId = "measure-chat"
deviceName = "measure-chat"
language = "zh-CN"
autoStart = false
online = true
downloadDir = $(ConvertTo-TomlString $downloads)
firewallPromptedExe = $(ConvertTo-TomlString $script:ExePath)
bcExePath = $(ConvertTo-TomlString $bcExe)
"@
    $ctx = Start-IsolatedApp -ExePath $script:ExePath -DataDir $dataDir -ConfigText $config
    $expectedMessages = $ConvoCount * $MessagesPerConvo
    $ready = Wait-IsolatedReady -Ctx $ctx -BasePort $port -ExpectedId "measure-chat" -ExpectedConversations $ConvoCount -ExpectedMessages $expectedMessages -ExpectedUnread 0
    $loaded = $ready.MeasureState
    Start-MeasurePhase -Ctx $ctx -Name "warmup"
    if ($WarmupSeconds -gt 0) {
      Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process exited during warmup"
    }
    Start-MeasurePhase -Ctx $ctx -Name "steady"
    $ctx.MeasureStartIndex = $ctx.Samples.Count
    Invoke-PollSampling -Ctx $ctx -DurationSeconds $Seconds -IntervalMs 250 -ExitedMessage "process exited during sampling"
    Stop-MeasurePhase -Ctx $ctx
    return Get-Summary -Ctx $ctx -ScenarioName "chat" -Details ([pscustomobject]@{
      conversations     = $ConvoCount
      messagesPerConvo  = $MessagesPerConvo
      totalMessages     = $ConvoCount * $MessagesPerConvo
      chatDatBytes      = $chatBytes
      verifiedMessages  = [int]$loaded.messages
      verifiedUnread    = [int]$loaded.unread
      listenAddress     = $loaded.listenAddress
    })
  } finally {
    Stop-IsolatedApp -Ctx $ctx
    Restore-MeasureEnv
    Remove-TempRoot -Root $tmp
  }
}

function Invoke-Transfer {
  $tmp = New-TempRoot
  $dataDir = Join-Path $tmp "data"
  $shareDir = Join-Path $tmp "share"
  $downloads = Join-Path $tmp "downloads"
  $ctx = $null
  try {
    New-Item -ItemType Directory -Path $shareDir -Force | Out-Null
    New-Item -ItemType Directory -Path $downloads -Force | Out-Null
    $fileBytes = [int64]$TransferFileMb * 1MB
    $chunk = New-Object byte[] (64KB)
    for ($i = 0; $i -lt $chunk.Length; $i++) { $chunk[$i] = [byte](($i * 31 + 7) % 251) }
    $names = @()
    for ($f = 0; $f -lt $TransferFiles; $f++) {
      $name = "file-{0:D2}.bin" -f $f
      $names += $name
      $path = Join-Path $shareDir $name
      $fs = [IO.File]::Open($path, [IO.FileMode]::Create, [IO.FileAccess]::Write, [IO.FileShare]::None)
      try {
        $left = $fileBytes
        while ($left -gt 0) {
          $write = [int][math]::Min([int64]$chunk.Length, $left)
          $fs.Write($chunk, 0, $write)
          $left -= $write
        }
      } finally {
        $fs.Dispose()
      }
    }
    $shareId = "measure-transfer-share"
    $port = Get-FreePort
    $bcExe = New-FakeBcExe -Root $tmp
    $config = @"
port = $port
deviceId = "measure-transfer"
deviceName = "measure-transfer"
language = "zh-CN"
autoStart = false
online = true
downloadDir = $(ConvertTo-TomlString $downloads)
firewallPromptedExe = $(ConvertTo-TomlString $script:ExePath)
bcExePath = $(ConvertTo-TomlString $bcExe)

[[shares]]
id = $(ConvertTo-TomlString $shareId)
name = "measure-transfer"
path = $(ConvertTo-TomlString $shareDir)
createdAt = "2026-12-23T00:00:00Z"
broadcastEnabled = true
includeHidden = false
allowWriteBack = true
"@
    $ctx = Start-IsolatedApp -ExePath $script:ExePath -DataDir $dataDir -ConfigText $config
    $ready = Wait-IsolatedReady -Ctx $ctx -BasePort $port -ExpectedId "measure-transfer"
    $actualPort = $ready.Port
    Start-MeasurePhase -Ctx $ctx -Name "warmup"
    if ($WarmupSeconds -gt 0) {
      Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process exited during warmup"
    }
    $urls = @()
    foreach ($name in $names) {
      $urls += "http://127.0.0.1:$actualPort/s/$shareId/$([uri]::EscapeDataString($name))?path=$([uri]::EscapeDataString($name))"
    }
    Start-MeasurePhase -Ctx $ctx -Name "load"
    $task = [OrbDropMeasure.HttpHelper]::DownloadAll($urls, $TransferRounds)
    $transferResult = Wait-TaskWithSampling -Ctx $ctx -Task $task -IntervalMs 50 -TimeoutSeconds 300
    $totalBytes = $transferResult.TotalBytes
    $elapsedMs = [double]$transferResult.ElapsedMs
    $transferMs = [math]::Round($elapsedMs, 0)
    $expected = [int64]$TransferFiles * $fileBytes * $TransferRounds
    if ($totalBytes -ne $expected) {
      throw "transfer read $totalBytes bytes, expected $expected"
    }
    Start-MeasurePhase -Ctx $ctx -Name "steady"
    $ctx.MeasureStartIndex = $ctx.Samples.Count
    Invoke-PollSampling -Ctx $ctx -DurationSeconds $Seconds -IntervalMs 250 -ExitedMessage "process exited during sampling"
    Stop-MeasurePhase -Ctx $ctx
    $mib = [math]::Round($totalBytes / 1MB, 1)
    $throughput = if ($elapsedMs -gt 0) { [math]::Round($mib / ($elapsedMs / 1000.0), 1) } else { 0 }
    return Get-Summary -Ctx $ctx -ScenarioName "transfer" -Details ([pscustomobject]@{
      mode              = "concurrent shared-link streaming downloads (server side)"
      files             = $TransferFiles
      fileSizeMb        = $TransferFileMb
      rounds            = $TransferRounds
      totalBytesRead    = $totalBytes
      transferMs        = $transferMs
      throughputMiBps   = $throughput
      listenAddress     = $ready.MeasureState.listenAddress
    })
  } finally {
    Stop-IsolatedApp -Ctx $ctx
    Restore-MeasureEnv
    Remove-TempRoot -Root $tmp
  }
}

function Invoke-Connections {
  if ($Connections -lt 1 -or $Connections -gt 48) {
    throw "-Connections 必须在 1..48 之间（回环连接名额 64，需给 HTTP 采样留余量）"
  }
  $tmp = New-TempRoot
  $dataDir = Join-Path $tmp "data"
  $downloads = Join-Path $tmp "downloads"
  $ctx = $null
  try {
    New-Item -ItemType Directory -Path $downloads -Force | Out-Null
    $port = Get-FreePort
    $localId = "measure-connections-" + (New-RandomHex -Bytes 4)
    $cfg = New-Object System.Text.StringBuilder
    [void]$cfg.AppendLine("port = $port")
    [void]$cfg.AppendLine("deviceId = $(ConvertTo-TomlString $localId)")
    [void]$cfg.AppendLine("deviceName = $(ConvertTo-TomlString $localId)")
    [void]$cfg.AppendLine('language = "zh-CN"')
    [void]$cfg.AppendLine("autoStart = false")
    [void]$cfg.AppendLine("online = true")
    [void]$cfg.AppendLine("downloadDir = $(ConvertTo-TomlString $downloads)")
    [void]$cfg.AppendLine("firewallPromptedExe = $(ConvertTo-TomlString $script:ExePath)")
    [void]$cfg.AppendLine("bcExePath = $(ConvertTo-TomlString (New-FakeBcExe -Root $tmp))")
    $tokens = @{}
    $peerIds = @()
    for ($i = 1; $i -le $Connections; $i++) {
      $peerId = ("measure-peer-{0:D2}-{1}" -f $i, (New-RandomHex -Bytes 4))
      $token = New-RandomHex -Bytes 24
      while ($tokens.ContainsValue($token)) { $token = New-RandomHex -Bytes 24 }
      $peerIds += $peerId
      $tokens[$peerId] = $token
      [void]$cfg.AppendLine("")
      [void]$cfg.AppendLine("[[peers]]")
      [void]$cfg.AppendLine("id = $(ConvertTo-TomlString $peerId)")
      [void]$cfg.AppendLine("name = $(ConvertTo-TomlString $peerId)")
      [void]$cfg.AppendLine('ip = "127.0.0.1"')
      [void]$cfg.AppendLine("port = 1")
      [void]$cfg.AppendLine("online = false")
      [void]$cfg.AppendLine("paired = true")
      [void]$cfg.AppendLine("autoConnect = false")
      [void]$cfg.AppendLine("paused = false")
    }
    $vaultJson = "{" + ($(foreach ($id in $peerIds) { '"' + $id + '":"' + $tokens[$id] + '"' }) -join ",") + "}"
    $vaultB64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($vaultJson))
    $vaultText = "ODBF 1`n$vaultB64`n"
    $ctx = Start-IsolatedApp -ExePath $script:ExePath -DataDir $dataDir -ConfigText $cfg.ToString() -VaultText $vaultText
    $ready = Wait-IsolatedReady -Ctx $ctx -BasePort $port -ExpectedId $localId
    $actualPort = $ready.Port
    Start-MeasurePhase -Ctx $ctx -Name "warmup"
    if ($WarmupSeconds -gt 0) {
      Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process exited during warmup"
    }
    $urls = @()
    foreach ($id in $peerIds) {
      $urls += "ws://127.0.0.1:$actualPort/events?token=$($tokens[$id])"
    }
    Start-MeasurePhase -Ctx $ctx -Name "load"
    [OrbDropMeasure.WsHold]::Reset()
    $openTask = [OrbDropMeasure.WsHold]::OpenAll($urls)
    $opened = Wait-TaskWithSampling -Ctx $ctx -Task $openTask -IntervalMs 100 -TimeoutSeconds 60
    if ($opened -ne $Connections) { throw "only $opened/$Connections WebSocket connections opened" }
    Start-MeasurePhase -Ctx $ctx -Name "steady"
    $ctx.MeasureStartIndex = $ctx.Samples.Count
    [OrbDropMeasure.WsHold]::ResetMinLive()
    $steadyStartMs = [double]$ctx.Stopwatch.Elapsed.TotalMilliseconds
    $steadyEndMs = $steadyStartMs + ($Seconds * 1000.0)
    $dropInjected = $false
    while ($true) {
      if (-not (Add-MeasureSample -Ctx $ctx)) { throw "process exited while holding connections" }
      $elapsedSteadyMs = [double]$ctx.Stopwatch.Elapsed.TotalMilliseconds - $steadyStartMs
      if ($script:TestConnectionDropMs -gt 0 -and -not $dropInjected -and $elapsedSteadyMs -ge $script:TestConnectionDropMs) {
        [void][OrbDropMeasure.WsHold]::AbortOne()
        $dropInjected = $true
        Start-Sleep -Milliseconds 120
      }
      $liveStats = [OrbDropMeasure.WsHold]::GetStats()
      if ($liveStats.Abnormal -gt 0 -or $liveStats.Live -ne $Connections) {
        throw "connection dropped during steady state: live=$($liveStats.Live)/$Connections minLive=$($liveStats.MinLive) abnormalClosed=$($liveStats.Abnormal)"
      }
      $remaining = $steadyEndMs - [double]$ctx.Stopwatch.Elapsed.TotalMilliseconds
      if ($remaining -le 0) { break }
      $sleepMs = [int][math]::Min(250.0, $remaining)
      if ($sleepMs -lt 1) { $sleepMs = 1 }
      Start-Sleep -Milliseconds $sleepMs
    }
    Stop-MeasurePhase -Ctx $ctx
    $stats = [OrbDropMeasure.WsHold]::GetStats()
    if ($stats.MinLive -lt $Connections -or $stats.Live -ne $Connections -or $stats.Abnormal -gt 0) {
      throw "steady connection stability check failed: minLive=$($stats.MinLive)/$Connections live=$($stats.Live) abnormalClosed=$($stats.Abnormal)"
    }
    $steadyMinLive = $stats.MinLive
    $closeResult = [OrbDropMeasure.WsHold]::CloseAll()
    if ($closeResult.StillLive -gt 0 -or $closeResult.AbnormalClosed -gt 0) {
      throw "connection close verification failed: stillLive=$($closeResult.StillLive) abnormalClosed=$($closeResult.AbnormalClosed)"
    }
    return Get-Summary -Ctx $ctx -ScenarioName "connections" -Details ([pscustomobject]@{
      requestedConnections      = $Connections
      openedConnections         = $opened
      steadyMinLiveConnections  = $steadyMinLive
      closedConnections         = $closeResult.Closed
      normalClosedConnections   = $closeResult.NormalClosed
      forcedAbortedConnections  = $closeResult.ForcedAborted
      abnormalClosedConnections = $closeResult.AbnormalClosed
      listenAddress             = $ready.MeasureState.listenAddress
      transport                 = "ws://127.0.0.1 (loopback-only measure mode, random isolated vault tokens)"
    })
  } finally {
    try { [OrbDropMeasure.WsHold]::CloseAll() | Out-Null } catch { }
    Stop-IsolatedApp -Ctx $ctx
    Restore-MeasureEnv
    Remove-TempRoot -Root $tmp
  }
}

function Invoke-Attach {
  if ($AttachPid -le 0) { throw "attach 场景需要 -AttachPid <pid>" }
  $proc = Get-Process -Id $AttachPid -ErrorAction SilentlyContinue
  if (-not $proc) { throw "process $AttachPid not found" }
  $ctx = [pscustomobject]@{
    Proc = $proc
    Stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    Samples = [System.Collections.Generic.List[object]]::new()
    MeasureStartIndex = 0
    DataDir = ""
    Phase = "warmup"
    PhaseStartMs = @{ "warmup" = 0.0 }
    PhaseEndMs = @{}
  }
  if ($WarmupSeconds -gt 0) {
    Invoke-PollSampling -Ctx $ctx -DurationSeconds $WarmupSeconds -IntervalMs 250 -ExitedMessage "process $AttachPid exited during warmup"
  }
  Start-MeasurePhase -Ctx $ctx -Name "steady"
  $ctx.MeasureStartIndex = $ctx.Samples.Count
  Invoke-PerSecondSampling -Ctx $ctx -Seconds $Seconds -ExitedMessage "process $AttachPid exited during sampling"
  Stop-MeasurePhase -Ctx $ctx
  $path = ""
  try { $path = $proc.Path } catch { }
  $script:ExePath = $path
  return Get-Summary -Ctx $ctx -ScenarioName "attach" -Details ([pscustomobject]@{
    pid         = $AttachPid
    processName = $proc.ProcessName
    path        = $path
    note        = "external process; not started/stopped by this script"
  })
}

$results = @()
try {
  Assert-ScenarioParameters -ScenarioName $Scenario
  if ($Scenario -eq "attach") {
    $script:ExePath = ""
  } else {
    $script:ExePath = (Resolve-Path -LiteralPath $Exe -ErrorAction Stop).Path
    if (-not (Test-Path -LiteralPath $script:ExePath -PathType Leaf)) {
      throw "-Exe 不是可执行文件: $script:ExePath"
    }
    Initialize-MeasureHelper
    Assert-MeasureCapability -ExePath $script:ExePath
  }
  switch ($Scenario) {
    "idle" { $results = @(Invoke-Idle) }
    "tree" { $results = @(Invoke-Tree) }
    "chat" { $results = @(Invoke-Chat) }
    "transfer" { $results = @(Invoke-Transfer) }
    "connections" { $results = @(Invoke-Connections) }
    "attach" { $results = @(Invoke-Attach) }
    "all" {
      $results = @(
        Invoke-Idle
        Invoke-Tree
        Invoke-Chat
        Invoke-Transfer
        Invoke-Connections
      )
    }
  }
} catch {
  Write-Error $_
  exit 1
}

if ($results.Count -eq 1) {
  $jsonText = $results[0] | ConvertTo-Json -Depth 8
} else {
  $jsonText = ConvertTo-Json -InputObject @($results) -Depth 8
}

if ($OutputPath) {
  Set-Content -LiteralPath $OutputPath -Value $jsonText -Encoding UTF8
}

if ($OutputFormat -eq "Table") {
  $columns = @(
    "scenario", "samples", "workingSetAvgMb", "peakWorkingSetMb",
    "privateAvgMb", "peakPrivateMb", "threadsAvg", "peakThreads",
    "handlesAvg", "peakHandles", "cpuSecondsTotal"
  )
  $rows = New-Object System.Collections.Generic.List[object]
  foreach ($r in $results) {
    $values = @()
    foreach ($col in $columns) { $values += [string]$r.$col }
    $rows.Add([string[]]$values)
  }
  $widths = @()
  for ($ci = 0; $ci -lt $columns.Count; $ci++) {
    $w = $columns[$ci].Length
    foreach ($row in $rows) {
      if ($row[$ci].Length -gt $w) { $w = $row[$ci].Length }
    }
    $widths += $w
  }
  $formatLine = {
    param([string[]]$vals)
    $parts = for ($ci = 0; $ci -lt $columns.Count; $ci++) {
      $vals[$ci].PadRight($widths[$ci])
    }
    ($parts -join "  ").TrimEnd()
  }
  Write-Output (& $formatLine $columns)
  Write-Output (& $formatLine ($columns | ForEach-Object { "-" * $_.Length }))
  foreach ($row in $rows) { Write-Output (& $formatLine $row) }
} else {
  Write-Output $jsonText
}
