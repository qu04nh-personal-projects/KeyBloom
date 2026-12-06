using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows;
using Forms = System.Windows.Forms;

namespace KeyboardManager.Wpf;

public partial class App : System.Windows.Application
{
    private Forms.NotifyIcon? _tray;
    private Icon? _trayIcon;
    private NotificationIsland? _island;
    private KeyboardHook? _hook;
    private MainWindow? _window;
    private Forms.ToolStripMenuItem? _pauseMenuItem;
    private Configuration? _config;
    private bool _allowExit;
    public static App CurrentApp => (App)System.Windows.Application.Current;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        try
        {
            _config = Configuration.Load();
            _hook = new KeyboardHook(_config);
            _hook.HotkeyTriggered += action => Dispatcher.InvokeAsync(() => RunAction(action));
            _island = new NotificationIsland();
            _window = new MainWindow();
            MainWindow = _window;
            _window.Show();
            SetupTray();
            Notify("Keyboard Manager", "Keyboard remapping is active.", NotificationKind.Success);
        }
        catch (Exception ex)
        {
            System.Windows.MessageBox.Show(ex.Message, "Keyboard Manager", MessageBoxButton.OK, MessageBoxImage.Error);
            Shutdown();
        }
    }

    private void SetupTray()
    {
        var menu = new Forms.ContextMenuStrip
        {
            Renderer = new DarkMenuRenderer(),
            ShowImageMargin = false,
            BackColor = Color.FromArgb(18, 23, 34),
            ForeColor = Color.FromArgb(232, 236, 244),
            Font = new Font("Segoe UI", 9.5f)
        };

        menu.Items.Add("Open settings", null, (_, _) => OpenSettings());
        _pauseMenuItem = new Forms.ToolStripMenuItem("Pause keyboard actions");
        _pauseMenuItem.Click += (_, _) => TogglePaused();
        menu.Items.Add(_pauseMenuItem);
        menu.Items.Add("Show / hide taskbar", null, (_, _) =>
        {
            WindowsActions.ToggleTaskbar();
            Notify("Taskbar", WindowsActions.IsHidden ? "Taskbar hidden" : "Taskbar shown", NotificationKind.Info);
        });
        menu.Items.Add("Toggle taskbar auto-hide", null, (_, _) =>
        {
            var on = WindowsActions.ToggleAutohide();
            Notify("Taskbar", on ? "Auto-hide enabled" : "Auto-hide disabled", NotificationKind.Info);
        });
        menu.Items.Add("Reload config", null, (_, _) => ReloadConfig());
        menu.Items.Add("Open config.toml", null, (_, _) => WindowsActions.OpenConfig());
        menu.Items.Add(new Forms.ToolStripSeparator());
        menu.Items.Add("Exit", null, (_, _) => ExitApplication());

        _trayIcon = CreateTrayIcon();
        _tray = new Forms.NotifyIcon
        {
            Icon = _trayIcon,
            Text = "Keyboard Manager",
            ContextMenuStrip = menu,
            Visible = true
        };
        _tray.DoubleClick += (_, _) => OpenSettings();
        _tray.MouseClick += (_, e) => { if (e.Button == Forms.MouseButtons.Left) OpenSettings(); };
    }

    private static Icon CreateTrayIcon()
    {
        var exePath = Environment.ProcessPath;
        if (!string.IsNullOrEmpty(exePath))
        {
            var extracted = Icon.ExtractAssociatedIcon(exePath);
            if (extracted != null)
            {
                return extracted;
            }
        }
        return SystemIcons.Application;
    }

    private void RunAction(string action)
    {
        var normalized = action.Trim();
        switch (normalized.ToLowerInvariant())
        {
            case "toggle_taskbar":
                WindowsActions.ToggleTaskbar();
                Notify("Taskbar", WindowsActions.IsHidden ? "Taskbar hidden" : "Taskbar shown", NotificationKind.Info);
                break;
            case "toggle_autohide":
                Notify("Taskbar", WindowsActions.ToggleAutohide() ? "Auto-hide enabled" : "Auto-hide disabled", NotificationKind.Info);
                break;
            case "reload":
                ReloadConfig();
                break;
            case "quit":
                ExitApplication();
                break;
            default:
                if (normalized.StartsWith("run:", StringComparison.OrdinalIgnoreCase))
                    WindowsActions.RunCommand(normalized[4..]);
                break;
        }
    }

    public bool SaveConfig(Configuration config)
    {
        try
        {
            config.Save();
            config.Validate();
            _config = config;
            _hook?.Update(config);
            Notify("Keyboard Manager", "Configuration saved and applied.", NotificationKind.Success);
            return true;
        }
        catch (Exception ex)
        {
            Notify("Configuration error", ex.Message, NotificationKind.Error);
            return false;
        }
    }

    public Configuration? GetConfig() => _config;

    public void ReloadConfig()
    {
        try
        {
            _config = Configuration.Load();
            _hook?.Update(_config);
            _window?.ReloadFromConfig();
            Notify("Keyboard Manager", "Configuration reloaded.", NotificationKind.Success);
        }
        catch (Exception ex)
        {
            Notify("Configuration error", ex.Message, NotificationKind.Error);
        }
    }

    private void TogglePaused()
    {
        if (_hook is null) return;
        _hook.SetPaused(!_hook.IsPaused);
        WindowsActions.IsPaused = _hook.IsPaused;
        _pauseMenuItem!.Text = _hook.IsPaused ? "Resume keyboard actions" : "Pause keyboard actions";
        _window?.SetPausedState(_hook.IsPaused);
        Notify(
            "Keyboard Manager",
            _hook.IsPaused ? "Keyboard actions paused." : "Keyboard actions active.",
            _hook.IsPaused ? NotificationKind.Warning : NotificationKind.Success);
    }

    public bool ToggleKeyboardPaused()
    {
        if (_hook is null) return false;
        _hook.SetPaused(!_hook.IsPaused);
        WindowsActions.IsPaused = _hook.IsPaused;
        _pauseMenuItem!.Text = _hook.IsPaused ? "Resume keyboard actions" : "Pause keyboard actions";
        _window?.SetPausedState(_hook.IsPaused);
        Notify(
            "Keyboard Manager",
            _hook.IsPaused ? "Keyboard actions paused." : "Keyboard actions active.",
            _hook.IsPaused ? NotificationKind.Warning : NotificationKind.Success);
        return _hook.IsPaused;
    }

    public static void Notify(string title, string message, NotificationKind kind = NotificationKind.Info)
    {
        var app = CurrentApp;
        if (app is null) return;
        app.Dispatcher.InvokeAsync(() =>
        {
            app._island ??= new NotificationIsland();
            app._island.ShowNotification(title, message, kind);
        });
    }

    private void OpenSettings()
    {
        if (_window is null) return;
        if (!_window.IsVisible) _window.Show();
        if (_window.WindowState == WindowState.Minimized) _window.WindowState = WindowState.Normal;
        _window.Activate();
    }

    private void ExitApplication()
    {
        _allowExit = true;
        _hook?.Dispose();
        _hook = null;
        WindowsActions.RestoreTaskbar();
        _island?.Close();
        _island = null;
        _tray?.Dispose();
        _tray = null;
        _trayIcon?.Dispose();
        _trayIcon = null;
        Shutdown();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _hook?.Dispose();
        _island?.Close();
        _tray?.Dispose();
        _trayIcon?.Dispose();
        base.OnExit(e);
    }

    public bool AllowExit => _allowExit;

    private sealed class DarkMenuRenderer : Forms.ToolStripProfessionalRenderer
    {
        public DarkMenuRenderer() : base(new DarkColorTable()) { }

        protected override void OnRenderItemText(Forms.ToolStripItemTextRenderEventArgs e)
        {
            e.TextColor = e.Item.Selected ? Color.White : Color.FromArgb(226, 232, 240);
            base.OnRenderItemText(e);
        }
    }

    private sealed class DarkColorTable : Forms.ProfessionalColorTable
    {
        public override Color MenuBorder => Color.FromArgb(42, 52, 70);
        public override Color MenuItemBorder => Color.FromArgb(59, 130, 246);
        public override Color MenuItemSelected => Color.FromArgb(37, 50, 74);
        public override Color MenuStripGradientBegin => Color.FromArgb(18, 23, 34);
        public override Color MenuStripGradientEnd => Color.FromArgb(18, 23, 34);
        public override Color ToolStripDropDownBackground => Color.FromArgb(18, 23, 34);
        public override Color SeparatorDark => Color.FromArgb(38, 47, 64);
        public override Color SeparatorLight => Color.FromArgb(38, 47, 64);
    }
}
