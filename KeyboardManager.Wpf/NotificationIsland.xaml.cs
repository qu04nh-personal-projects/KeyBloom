using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using Color = System.Windows.Media.Color;

namespace KeyboardManager.Wpf;

public enum NotificationKind
{
    Info,
    Success,
    Warning,
    Error
}

public partial class NotificationIsland : Window
{
    private const int GwlExStyle = -20;
    private const int WsExTransparent = 0x00000020;
    private const int WsExToolWindow = 0x00000080;
    private const int WsExNoActivate = 0x08000000;

    private readonly DispatcherTimer _hideTimer;
    private bool _isClosingAnim;

    public NotificationIsland()
    {
        InitializeComponent();
        Opacity = 0;
        _hideTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(2600) };
        _hideTimer.Tick += (_, _) =>
        {
            _hideTimer.Stop();
            AnimateOut();
        };
    }

    protected override void OnSourceInitialized(EventArgs e)
    {
        base.OnSourceInitialized(e);
        var hwnd = new WindowInteropHelper(this).Handle;
        var exStyle = GetWindowLong(hwnd, GwlExStyle);
        SetWindowLong(hwnd, GwlExStyle, exStyle | WsExTransparent | WsExToolWindow | WsExNoActivate);
    }

    private void PillBorder_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        var w = e.NewSize.Width;
        var h = e.NewSize.Height;
        if (w <= 0 || h <= 0) return;

        var radius = Math.Min(28, h / 2.0);
        PillBorder.CornerRadius = new CornerRadius(radius);
        AuroraLayer.Clip = new RectangleGeometry(new Rect(0, 0, w, h), radius, radius);
    }

    public void ShowNotification(string title, string message, NotificationKind kind = NotificationKind.Info)
    {
        _hideTimer.Stop();
        _isClosingAnim = false;

        TitleText.Text = title;
        MessageText.Text = message;
        ApplyTheme(kind);

        if (!IsVisible)
        {
            Opacity = 0;
            Show();
        }

        UpdateLayout();
        PositionTopCenter();
        AnimateIn();
        StartAuroraDrift();
        _hideTimer.Start();
    }

    private void PositionTopCenter()
    {
        var workArea = SystemParameters.WorkArea;
        var screenWidth = SystemParameters.PrimaryScreenWidth;
        var width = ActualWidth > 0 ? ActualWidth : DesiredSize.Width;
        Left = (screenWidth - width) / 2.0;
        Top = Math.Max(0, workArea.Top + 6);
    }

    private void ApplyTheme(NotificationKind kind)
    {
        var (dot, badgeBg, b1a, b1b, b2a, b2b, b3) = kind switch
        {
            NotificationKind.Success => (
                Color.FromRgb(16, 185, 129),
                Color.FromArgb(30, 16, 185, 129),
                Color.FromRgb(52, 211, 153),
                Color.FromRgb(56, 189, 248),
                Color.FromRgb(110, 231, 183),
                Color.FromRgb(167, 243, 208),
                Color.FromRgb(96, 165, 250)),
            NotificationKind.Warning => (
                Color.FromRgb(245, 158, 11),
                Color.FromArgb(32, 245, 158, 11),
                Color.FromRgb(251, 191, 36),
                Color.FromRgb(251, 146, 60),
                Color.FromRgb(251, 113, 133),
                Color.FromRgb(253, 186, 116),
                Color.FromRgb(244, 114, 182)),
            NotificationKind.Error => (
                Color.FromRgb(239, 68, 68),
                Color.FromArgb(30, 239, 68, 68),
                Color.FromRgb(248, 113, 113),
                Color.FromRgb(244, 63, 94),
                Color.FromRgb(251, 146, 60),
                Color.FromRgb(253, 164, 175),
                Color.FromRgb(192, 132, 252)),
            _ => (
                Color.FromRgb(59, 130, 246),
                Color.FromArgb(26, 59, 130, 246),
                Color.FromRgb(56, 189, 248),
                Color.FromRgb(59, 130, 246),
                Color.FromRgb(251, 113, 133),
                Color.FromRgb(253, 186, 116),
                Color.FromRgb(167, 139, 250))
        };

        BadgeBg.Background = new SolidColorBrush(badgeBg);
        BadgePulse.Fill = new SolidColorBrush(dot);
        Blob1Color1.Color = b1a;
        Blob1Color2.Color = b1b;
        Blob2Color1.Color = b2a;
        Blob2Color2.Color = b2b;
        Blob3Color1.Color = b3;
    }

    private void StartAuroraDrift()
    {
        var ease = new SineEase { EasingMode = EasingMode.EaseInOut };

        Blob1Translate.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(-26, 16, TimeSpan.FromMilliseconds(2200))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever,
            EasingFunction = ease
        });
        Blob1Translate.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-4, 10, TimeSpan.FromMilliseconds(1800))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever,
            EasingFunction = ease
        });

        Blob2Translate.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(18, -32, TimeSpan.FromMilliseconds(2400))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever,
            EasingFunction = ease
        });
        Blob2Translate.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(4, -8, TimeSpan.FromMilliseconds(1900))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever,
            EasingFunction = ease
        });

        Blob3Translate.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(-14, 24, TimeSpan.FromMilliseconds(2600))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever,
            EasingFunction = ease
        });
    }

    private void StopAuroraDrift()
    {
        Blob1Translate.BeginAnimation(TranslateTransform.XProperty, null);
        Blob1Translate.BeginAnimation(TranslateTransform.YProperty, null);
        Blob2Translate.BeginAnimation(TranslateTransform.XProperty, null);
        Blob2Translate.BeginAnimation(TranslateTransform.YProperty, null);
        Blob3Translate.BeginAnimation(TranslateTransform.XProperty, null);
    }

    private void AnimateIn()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        var duration = TimeSpan.FromMilliseconds(300);

        BeginAnimation(OpacityProperty, new DoubleAnimation(Opacity, 1.0, duration) { EasingFunction = ease });
        PillTranslate.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-16, 0, duration) { EasingFunction = ease });
        PillScale.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(0.92, 1.0, duration) { EasingFunction = ease });
        PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(0.92, 1.0, duration) { EasingFunction = ease });
    }

    private void AnimateOut()
    {
        if (_isClosingAnim) return;
        _isClosingAnim = true;

        var ease = new CubicEase { EasingMode = EasingMode.EaseIn };
        var duration = TimeSpan.FromMilliseconds(240);

        var fade = new DoubleAnimation(Opacity, 0.0, duration) { EasingFunction = ease };
        fade.Completed += (_, _) =>
        {
            if (_isClosingAnim)
            {
                StopAuroraDrift();
                Hide();
            }
        };

        BeginAnimation(OpacityProperty, fade);
        PillTranslate.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(0, -14, duration) { EasingFunction = ease });
        PillScale.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(1.0, 0.94, duration) { EasingFunction = ease });
        PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(1.0, 0.94, duration) { EasingFunction = ease });
    }

    [DllImport("user32.dll")]
    private static extern int GetWindowLong(IntPtr hWnd, int nIndex);

    [DllImport("user32.dll")]
    private static extern int SetWindowLong(IntPtr hWnd, int nIndex, int dwNewLong);
}
