using System.Collections.ObjectModel;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Color = System.Windows.Media.Color;

namespace KeyboardManager.Wpf;

public partial class MainWindow : Window
{
    private readonly ObservableCollection<RemapEntry> _remaps = [];
    private readonly ObservableCollection<HotkeyEntry> _hotkeys = [];
    private bool _loading;

    public MainWindow()
    {
        InitializeComponent();
        RemapGrid.ItemsSource = _remaps;
        HotkeyGrid.ItemsSource = _hotkeys;
        _remaps.CollectionChanged += (_, _) => UpdateCounts();
        _hotkeys.CollectionChanged += (_, _) => UpdateCounts();
        ReloadFromConfig();
        _loading = true;
        AutostartCheck.IsChecked = WindowsActions.IsAutostartEnabled;
        _loading = false;
        Closing += OnClosing;
        StateChanged += OnStateChanged;
    }

    private void OnStateChanged(object? sender, EventArgs e)
    {
        RootBorder.Padding = WindowState == WindowState.Maximized
            ? new Thickness(7)
            : new Thickness(0);
    }

    private void UpdateCounts()
    {
        RemapCountText.Text = _remaps.Count.ToString();
        HotkeyCountText.Text = _hotkeys.Count.ToString();
    }

    public void ReloadFromConfig()
    {
        var config = App.CurrentApp.GetConfig();
        if (config is null) return;
        _loading = true;
        _remaps.Clear();
        foreach (var entry in config.Remaps) _remaps.Add(new RemapEntry { From = entry.From, To = entry.To });
        _hotkeys.Clear();
        foreach (var entry in config.Hotkeys) _hotkeys.Add(new HotkeyEntry { Keys = entry.Keys, Action = entry.Action });
        _loading = false;
        UpdateCounts();
    }

    private void OnClosing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        if (App.CurrentApp.AllowExit) return;
        e.Cancel = true;
        Hide();
    }

    private void MinimizeClick(object sender, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void MaximizeClick(object sender, RoutedEventArgs e)
        => WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void CloseClick(object sender, RoutedEventArgs e) => Close();

    private void AddRemapClick(object sender, RoutedEventArgs e) => _remaps.Add(new RemapEntry { From = "", To = "" });
    private void RemoveRemapClick(object sender, RoutedEventArgs e) { if (RemapGrid.SelectedItem is RemapEntry row) _remaps.Remove(row); }
    private void AddHotkeyClick(object sender, RoutedEventArgs e) => _hotkeys.Add(new HotkeyEntry { Keys = "Ctrl+Alt+", Action = "run:" });
    private void RemoveHotkeyClick(object sender, RoutedEventArgs e) { if (HotkeyGrid.SelectedItem is HotkeyEntry row) _hotkeys.Remove(row); }

    private void GridCellEditEnding(object sender, DataGridCellEditEndingEventArgs e)
    {
        Dispatcher.BeginInvoke(() => ((System.Windows.Controls.DataGrid)sender).CommitEdit(DataGridEditingUnit.Row, true));
    }

    private void SaveClick(object sender, RoutedEventArgs e)
    {
        RemapGrid.CommitEdit(DataGridEditingUnit.Cell, true);
        RemapGrid.CommitEdit(DataGridEditingUnit.Row, true);
        HotkeyGrid.CommitEdit(DataGridEditingUnit.Cell, true);
        HotkeyGrid.CommitEdit(DataGridEditingUnit.Row, true);
        var config = new Configuration { Remaps = _remaps.ToList(), Hotkeys = _hotkeys.ToList() };
        try { config.Validate(); }
        catch (Exception ex)
        {
            App.Notify("Check your configuration", ex.Message, NotificationKind.Warning);
            return;
        }
        if (App.CurrentApp.SaveConfig(config)) StatusText.Text = "Active · saved";
    }

    private void ReloadClick(object sender, RoutedEventArgs e) => App.CurrentApp.ReloadConfig();

    private void PreviewToastClick(object sender, RoutedEventArgs e)
        => App.Notify("Keyboard Manager", "Floating notification bar is ready.", NotificationKind.Info);

    private void OpenConfigClick(object sender, RoutedEventArgs e)
    {
        try { WindowsActions.OpenConfig(); }
        catch (Exception ex) { App.Notify("Keyboard Manager", ex.Message, NotificationKind.Error); }
    }

    private void PauseClick(object sender, RoutedEventArgs e)
    {
        var paused = App.CurrentApp.ToggleKeyboardPaused();
        SetPausedState(paused);
    }

    public void SetPausedState(bool paused)
    {
        PauseButton.Content = paused ? "Resume" : "Pause";
        StatusText.Text = paused ? "Paused" : "Active";
        if (paused)
        {
            StatusDot.Fill = new SolidColorBrush(Color.FromRgb(251, 191, 36));
            StatusText.Foreground = new SolidColorBrush(Color.FromRgb(253, 230, 138));
            StatusBadge.Background = new SolidColorBrush(Color.FromRgb(38, 28, 14));
            StatusBadge.BorderBrush = new SolidColorBrush(Color.FromRgb(120, 82, 22));
        }
        else
        {
            StatusDot.Fill = new SolidColorBrush(Color.FromRgb(52, 211, 153));
            StatusText.Foreground = new SolidColorBrush(Color.FromRgb(167, 243, 208));
            StatusBadge.Background = new SolidColorBrush(Color.FromRgb(16, 37, 31));
            StatusBadge.BorderBrush = new SolidColorBrush(Color.FromRgb(31, 77, 62));
        }
    }

    private void AutostartChanged(object sender, RoutedEventArgs e)
    {
        if (_loading || AutostartCheck.IsChecked is not bool enabled) return;
        try { WindowsActions.SetAutostart(enabled); }
        catch (Exception ex)
        {
            _loading = true;
            AutostartCheck.IsChecked = !enabled;
            _loading = false;
            App.Notify("Startup setting", ex.Message, NotificationKind.Error);
        }
    }
}
