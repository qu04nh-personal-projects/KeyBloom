using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Windows.Threading;

namespace KeyboardManager.Wpf;

internal sealed class KeyboardHook : IDisposable
{
    private const int WhKeyboardLl = 13;
    private const int HcAction = 0;
    private const uint WmKeyDown = 0x0100, WmKeyUp = 0x0101, WmSysKeyDown = 0x0104, WmSysKeyUp = 0x0105;
    private const nuint Marker = 0x4B424D47;
    private readonly HookProc _proc;
    private readonly HashSet<uint> _swallowed = [];
    private IntPtr _handle;
    private Configuration _config;
    private bool _paused;
    private bool _disposed;

    public event Action<string>? HotkeyTriggered;

    public KeyboardHook(Configuration config)
    {
        _config = config;
        _proc = Callback;
        _handle = SetWindowsHookEx(WhKeyboardLl, _proc, GetModuleHandle(null), 0);
        if (_handle == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not install the global keyboard hook.");
    }

    public bool IsPaused => _paused;
    public void SetPaused(bool value) { _paused = value; if (value) _swallowed.Clear(); }
    public void Update(Configuration config) { _config = config; _swallowed.Clear(); }

    private IntPtr Callback(int code, IntPtr wParam, IntPtr lParam)
    {
        if (code == HcAction)
        {
            var data = Marshal.PtrToStructure<KbdLlHookStruct>(lParam);
            if (data.ExtraInfo != Marker)
            {
                var vk = data.VirtualKey;
                var keyUp = (uint)wParam == WmKeyUp || (uint)wParam == WmSysKeyUp;
                if (_swallowed.Contains(vk))
                {
                    if (keyUp) { _swallowed.Remove(vk); return new IntPtr(1); }
                    if ((GetAsyncKeyState((int)vk) & 0x8000) != 0) return new IntPtr(1);
                    _swallowed.Remove(vk);
                }

                if (!_paused && !keyUp)
                {
                    var mods = CurrentModifiers();
                    var hotkey = _config.ParsedHotkeys.FirstOrDefault(h => h.Key == vk && h.Modifiers == mods);
                    if (hotkey is null)
                    {
                        var remapped = _config.ParsedRemaps.FirstOrDefault(r => r.From == vk);
                        if (remapped is not null)
                            hotkey = _config.ParsedHotkeys.FirstOrDefault(h => h.Key == remapped.To && h.Modifiers == mods);
                    }
                    if (hotkey is not null)
                    {
                        _swallowed.Add(vk);
                        if ((mods & 0x0A) != 0) { SendKey(0xE8, false); SendKey(0xE8, true); }
                        HotkeyTriggered?.Invoke(hotkey.Action);
                        return new IntPtr(1);
                    }
                }

                if (!_paused)
                {
                    var remap = _config.ParsedRemaps.FirstOrDefault(r => r.From == vk);
                    if (remap is not null)
                    {
                        SendKey(remap.To, keyUp);
                        return new IntPtr(1);
                    }
                }
            }
        }
        return CallNextHookEx(_handle, code, wParam, lParam);
    }

    private static uint CurrentModifiers()
    {
        uint m = 0;
        if (Down(0x11)) m |= 1;
        if (Down(0x12)) m |= 2;
        if (Down(0x10)) m |= 4;
        if (Down(0x5B) || Down(0x5C)) m |= 8;
        return m;
    }

    private static bool Down(uint vk) => (GetAsyncKeyState((int)vk) & 0x8000) != 0;

    private static void SendKey(uint vk, bool up)
    {
        uint flags = up ? 0x0002u : 0u;
        if (vk is >= 0x21 and <= 0x28 or >= 0x2C and <= 0x2E or >= 0x5B and <= 0x5D or 0x6F or 0x90 or 0xA3 or 0xA5)
            flags |= 0x0001;
        var input = new Input { Type = 1, Keyboard = new KeyboardInput { Vk = (ushort)vk, Flags = flags, ExtraInfo = Marker } };
        _ = SendInput(1, [input], Marshal.SizeOf<Input>());
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (_handle != IntPtr.Zero) UnhookWindowsHookEx(_handle);
        _handle = IntPtr.Zero;
        GC.KeepAlive(_proc);
    }

    private delegate IntPtr HookProc(int code, IntPtr wParam, IntPtr lParam);
    [StructLayout(LayoutKind.Sequential)] private struct KbdLlHookStruct { public uint VirtualKey, ScanCode, Flags, Time; public nuint ExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] private struct KeyboardInput { public ushort Vk, Scan; public uint Flags, Time; public nuint ExtraInfo; }
    [StructLayout(LayoutKind.Explicit, Size = 40)] private struct InputUnion { [FieldOffset(0)] public KeyboardInput Keyboard; }
    [StructLayout(LayoutKind.Sequential, Size = 40)] private struct Input { public uint Type; public KeyboardInput Keyboard; }

    [DllImport("user32.dll", SetLastError = true)] private static extern IntPtr SetWindowsHookEx(int idHook, HookProc callback, IntPtr module, uint threadId);
    [DllImport("user32.dll")] private static extern IntPtr CallNextHookEx(IntPtr hook, int code, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool UnhookWindowsHookEx(IntPtr hook);
    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int virtualKey);
    [DllImport("user32.dll", SetLastError = true)] private static extern uint SendInput(uint count, [In] Input[] inputs, int size);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr GetModuleHandle(string? moduleName);
}
