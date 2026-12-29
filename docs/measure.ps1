#Requires -PSEdition Desktop

# Opens a picture in one or more viewers, in turns, and measures all of them the same way:
#
#   .\docs\measure.ps1 -Picture photo.jpg -Programs .\target\release\lynceus.exe, C:\Other\viewer.exe
#
# "Complete" is the time from starting the program until its window looks the way it stays: the
# window is copied again and again, and the first copy that is the same as the last one counts.
# The very first round is left out, because it has to read programs and picture from the disk.
# Close the viewers before. Many of them hand the picture to a window that is open already, and
# then there is nothing to measure.

param(
    [Parameter(Mandatory)] [string] $Picture,
    [Parameter(Mandatory)] [string[]] $Programs,
    [int] $Rounds = 5,
    # How long each window is watched. It has to be longer than the slowest one needs.
    [int] $Milliseconds = 1500
)

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Threading;

public class Result { public double Seen, Complete, Memory, Cpu; }

public static class Measure {
    delegate bool Each(IntPtr window, IntPtr parameter);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [DllImport("user32")] static extern bool EnumWindows(Each each, IntPtr parameter);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr window, out RECT area);
    [DllImport("user32")] static extern bool PrintWindow(IntPtr window, IntPtr dc, int flags);
    [DllImport("user32")] static extern bool PostMessage(IntPtr window, int message, IntPtr w, IntPtr l);
    [DllImport("user32")] static extern int GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32")] static extern bool SetProcessDPIAware();
    [DllImport("dwmapi")] static extern int DwmGetWindowAttribute(IntPtr window, int what, out int value, int size);

    static IntPtr WindowOf(int process) {
        var found = IntPtr.Zero;
        EnumWindows((window, _) => {
            int id, cloaked; RECT r;
            GetWindowThreadProcessId(window, out id);
            if (id != process || !IsWindowVisible(window)) return true;
            DwmGetWindowAttribute(window, 14, out cloaked, 4);
            GetWindowRect(window, out r);
            if (cloaked != 0 || r.R - r.L < 300 || r.B - r.T < 200) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    static int[] Copy(IntPtr window) {
        RECT r; GetWindowRect(window, out r);
        int width = r.R - r.L, height = r.B - r.T;
        using (var bitmap = new Bitmap(width, height, PixelFormat.Format32bppRgb)) {
            using (var g = Graphics.FromImage(bitmap)) { var dc = g.GetHdc(); PrintWindow(window, dc, 2); g.ReleaseHdc(dc); }
            var data = bitmap.LockBits(new Rectangle(0, 0, width, height), ImageLockMode.ReadOnly, bitmap.PixelFormat);
            var pixels = new int[width * height];
            Marshal.Copy(data.Scan0, pixels, 0, pixels.Length);
            bitmap.UnlockBits(data);
            return pixels;
        }
    }

    // How many pictures are in the folder may be added a little later, the picture itself not.
    static bool Same(int[] a, int[] b, double tolerance) {
        if (a.Length != b.Length) return false;
        int other = 0;
        for (int i = 0; i < a.Length; i++) if ((a[i] & 0xF0F0F0) != (b[i] & 0xF0F0F0)) other++;
        return other <= a.Length * tolerance;
    }

    public static Result Open(string program, string picture, int milliseconds) {
        SetProcessDPIAware();
        var copies = new List<KeyValuePair<double, int[]>>();
        var window = IntPtr.Zero;
        var clock = Stopwatch.StartNew();
        using (var process = Process.Start(new ProcessStartInfo(program, "\"" + picture + "\"") { UseShellExecute = false })) {
            while (clock.ElapsedMilliseconds < milliseconds) {
                if (window == IntPtr.Zero) window = WindowOf(process.Id);
                if (window == IntPtr.Zero) { Thread.Sleep(1); continue; }
                double now = clock.Elapsed.TotalMilliseconds;
                var copy = Copy(window);
                if (copies.Count == 0 || !Same(copy, copies[copies.Count - 1].Value, 0))
                    copies.Add(new KeyValuePair<double, int[]>(now, copy));
                Thread.Sleep(4);
            }
            if (copies.Count == 0) throw new Exception("No window of " + program + " appeared");
            process.Refresh();
            var result = new Result {
                Seen = copies[0].Key,
                Memory = process.PrivateMemorySize64 / 1048576.0,
                Cpu = process.TotalProcessorTime.TotalMilliseconds,
            };
            var last = copies[copies.Count - 1].Value;
            foreach (var copy in copies) if (Same(copy.Value, last, 0.004)) { result.Complete = copy.Key; break; }
            PostMessage(window, 0x10, IntPtr.Zero, IntPtr.Zero);
            process.WaitForExit(3000);
            Thread.Sleep(300);
            return result;
        }
    }
}
'@

function Get-Median($numbers) {
    $sorted = @($numbers | Sort-Object)
    $sorted[[math]::Floor($sorted.Count / 2)]
}

$Picture = (Resolve-Path -LiteralPath $Picture).Path
$Programs = $Programs | ForEach-Object { (Resolve-Path -LiteralPath $_).Path }
$results = @{}
# Settings of its own, so that the window of a Lynceus in use stays where it is.
$env:LYNCEUS_PROFILE = Join-Path $env:TEMP 'lynceus-measure'
foreach ($round in 0..$Rounds) {
    foreach ($program in $Programs) {
        $result = [Measure]::Open($program, $Picture, $Milliseconds)
        if ($round) { $results[$program] += @($result) }
    }
}

$Programs | ForEach-Object {
    $all = $results[$_]
    [pscustomobject]@{
        Program         = Split-Path $_ -Leaf
        'Visible (ms)'  = [math]::Round((Get-Median $all.Seen))
        'Complete (ms)' = [math]::Round((Get-Median $all.Complete))
        'Slowest (ms)'  = [math]::Round(($all.Complete | Measure-Object -Maximum).Maximum)
        'Memory (MB)'   = [math]::Round((Get-Median $all.Memory), 1)
        'CPU (ms)'      = [math]::Round((Get-Median $all.Cpu))
    }
} | Format-Table -AutoSize

Remove-Item -Recurse $env:LYNCEUS_PROFILE -ErrorAction SilentlyContinue
Remove-Item Env:LYNCEUS_PROFILE
