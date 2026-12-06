using Microsoft.Win32;
using System.Diagnostics;
using System.Runtime.InteropServices;

namespace KeyboardManager.Wpf;

internal static class WindowsActions
{
    private static bool _hidden;
    private static readonly IntPtr HwndBottom = new(1);
    private const int SwHide = 0, SwShow = 5;
    private const uint AbmGetState = 4, AbmSetState = 10, AbsAutoHide = 1, AbsAlwaysOnTop = 2;

    public static bool IsPaused { get; set; }
    public static bool IsHidden
    {
        get
        {
            if (!_hidden) return false;
            var taskbar = FindWindow("Shell_TrayWnd", null);
            if (taskbar != IntPtr.Zero && IsWindowVisible(taskbar)) _hidden = false;
            return _hidden;
        }
    }

    public static bool IsAutohide
    {
        get { var data = AppBarData.Create(); return (SHAppBarMessage(AbmGetState, ref data) & AbsAutoHide) != 0; }
    }

    public static void ToggleTaskbar()
    {
        if (IsHidden) { RestoreTaskbar(); return; }
        _hidden = true;
        SetAutohide(true);
        SetTaskbarVisible(false);
    }

    public static void RestoreTaskbar()
    {
        if (_hidden) { _hidden = false; SetAutohide(false); }
        SetTaskbarVisible(true);
    }

    public static bool ToggleAutohide()
    {
        if (IsHidden)
        {
            _hidden = false;
            SetTaskbarVisible(true);
            SetAutohide(true);
            return true;
        }
        var next = !IsAutohide;
        SetAutohide(next);
        return next;
    }

    private static void SetTaskbarVisible(bool visible)
    {
        var command = visible ? SwShow : SwHide;
        var main = FindWindow("Shell_TrayWnd", null);
        if (main != IntPtr.Zero) ShowWindow(main, command);
        var previous = IntPtr.Zero;
        while (true)
        {
            var next = FindWindowEx(IntPtr.Zero, previous, "Shell_SecondaryTrayWnd", null);
            if (next == IntPtr.Zero) break;
            ShowWindow(next, command);
            previous = next;
        }
    }

    private static void SetAutohide(bool enabled)
    {
        var data = AppBarData.Create();
        data.LParam = new IntPtr(enabled ? AbsAutoHide : AbsAlwaysOnTop);
        SHAppBarMessage(AbmSetState, ref data);
    }

    public static bool IsAutostartEnabled => Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run")?.GetValue("KeyboardManager") is not null;

    public static void SetAutostart(bool enabled)
    {
        using var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true)
            ?? Registry.CurrentUser.CreateSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run");
        if (enabled) key.SetValue("KeyboardManager", $"\"{Environment.ProcessPath ?? Process.GetCurrentProcess().MainModule!.FileName}\"");
        else key.DeleteValue("KeyboardManager", false);
    }

    public static void RunCommand(string command)
    {
        var trimmed = command.Trim();
        if (trimmed.Length == 0) return;
        try
        {
            Process.Start(new ProcessStartInfo { FileName = "cmd.exe", Arguments = "/C " + trimmed, UseShellExecute = false, CreateNoWindow = true });
        }
        catch (Exception ex) { App.Notify("Command failed", ex.Message, NotificationKind.Error); }
    }

    public static void OpenConfig() => Process.Start(new ProcessStartInfo(Configuration.PathName) { UseShellExecute = true });

    [StructLayout(LayoutKind.Sequential)] private struct NativeRect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] private struct AppBarData
    {
        public uint CbSize; public IntPtr Hwnd; public uint CallbackMessage, Edge; public NativeRect Rc; public IntPtr LParam;
        public static AppBarData Create() => new() { CbSize = (uint)Marshal.SizeOf<AppBarData>() };
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string className, string? windowName);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string? windowName);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hwnd, int command);
    [DllImport("shell32.dll")] private static extern uint SHAppBarMessage(uint message, ref AppBarData data);
}
