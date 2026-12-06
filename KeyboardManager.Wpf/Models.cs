using System.Text;
using System.Text.RegularExpressions;
using System.IO;

namespace KeyboardManager.Wpf;

public sealed class RemapEntry
{
    public string From { get; set; } = "";
    public string To { get; set; } = "";
}

public sealed class HotkeyEntry
{
    public string Keys { get; set; } = "";
    public string Action { get; set; } = "";
}

public sealed record Binding(uint From, uint To);
public sealed record Hotkey(uint Modifiers, uint Key, string Action);

public sealed class Configuration
{
    public List<RemapEntry> Remaps { get; set; } = [];
    public List<HotkeyEntry> Hotkeys { get; set; } = [];
    public List<Binding> ParsedRemaps { get; set; } = [];
    public List<Hotkey> ParsedHotkeys { get; set; } = [];

    public static string PathName => Path.Combine(AppContext.BaseDirectory, "config.toml");
    private static string DefaultText => """
        # Keyboard Manager configuration
        [[remap]]
        from = "CapsLock"
        to = "Esc"

        [[hotkey]]
        keys = "Ctrl+Alt+T"
        action = "toggle_taskbar"

        [[hotkey]]
        keys = "Ctrl+Alt+H"
        action = "toggle_autohide"

        [[hotkey]]
        keys = "Ctrl+Alt+R"
        action = "reload"

        [[hotkey]]
        keys = "Ctrl+Alt+Q"
        action = "quit"

        [[hotkey]]
        keys = "Ctrl+Alt+N"
        action = "run:notepad.exe"
        """;

    public static Configuration Load()
    {
        if (!File.Exists(PathName)) File.WriteAllText(PathName, DefaultText, new UTF8Encoding(false));
        return Parse(File.ReadAllText(PathName));
    }

    public void Save()
    {
        Validate();
        var b = new StringBuilder("# Keyboard Manager configuration\n");
        foreach (var r in Remaps)
        {
            b.Append("\n[[remap]]\nfrom = ").Append(Quote(r.From)).Append("\nto = ").Append(Quote(r.To)).Append('\n');
        }
        foreach (var h in Hotkeys)
        {
            b.Append("\n[[hotkey]]\nkeys = ").Append(Quote(h.Keys)).Append("\naction = ").Append(Quote(h.Action)).Append('\n');
        }
        File.WriteAllText(PathName, b.ToString(), new UTF8Encoding(false));
    }

    public void Validate()
    {
        ParsedRemaps = Remaps.Select(r => new Binding(ParseKey(r.From), ParseKey(r.To))).ToList();
        ParsedHotkeys = Hotkeys.Select(h =>
        {
            var (mods, key) = ParseCombo(h.Keys);
            var action = h.Action.Trim();
            if (action.StartsWith("run:", StringComparison.OrdinalIgnoreCase) && action[4..].Trim().Length == 0)
                throw new FormatException("Action run: needs a command.");
            if (!action.StartsWith("run:", StringComparison.OrdinalIgnoreCase) &&
                !new[] { "toggle_taskbar", "toggle_autohide", "reload", "quit" }.Contains(action, StringComparer.OrdinalIgnoreCase))
                throw new FormatException($"Unknown action '{action}'.");
            return new Hotkey(mods, key, action);
        }).ToList();
    }

    private static Configuration Parse(string text)
    {
        var c = new Configuration();
        string? section = null;
        var item = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        void Flush()
        {
            if (section == "remap" && item.Count > 0) c.Remaps.Add(new() { From = item.GetValueOrDefault("from", ""), To = item.GetValueOrDefault("to", "") });
            if (section == "hotkey" && item.Count > 0) c.Hotkeys.Add(new() { Keys = item.GetValueOrDefault("keys", ""), Action = item.GetValueOrDefault("action", "") });
            item = new(StringComparer.OrdinalIgnoreCase);
        }
        foreach (var raw in text.Split('\n'))
        {
            var line = raw.Trim();
            if (line.Length == 0 || line.StartsWith('#')) continue;
            if (line.StartsWith("[[") && line.EndsWith("]]")) { Flush(); section = line[2..^2].Trim(); continue; }
            var m = Regex.Match(line, "^([A-Za-z_]+)\\s*=\\s*\"(.*)\"\\s*$");
            if (m.Success) item[m.Groups[1].Value] = m.Groups[2].Value.Replace("\\\"", "\"").Replace("\\\\", "\\");
        }
        Flush();
        c.Validate();
        return c;
    }

    private static string Quote(string s) => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";

    public static uint ParseKey(string name)
    {
        var n = name.Trim().ToLowerInvariant();
        if (n.Length == 1 && (char.IsAsciiLetterOrDigit(n[0]))) return char.ToUpperInvariant(n[0]);
        if (n.Length >= 2 && n[0] == 'f' && int.TryParse(n[1..], out var f) && f is >= 1 and <= 24) return (uint)(0x6F + f);
        if (n.StartsWith("numpad") && int.TryParse(n[6..], out var np) && np is >= 0 and <= 9) return (uint)(0x60 + np);
        return n switch
        {
            "backspace" or "bksp" => 0x08, "tab" => 0x09, "enter" or "return" => 0x0D,
            "pause" => 0x13, "capslock" or "caps" => 0x14, "esc" or "escape" => 0x1B, "space" or "spacebar" => 0x20,
            "pageup" or "pgup" => 0x21, "pagedown" or "pgdn" => 0x22, "end" => 0x23, "home" => 0x24,
            "left" => 0x25, "up" => 0x26, "right" => 0x27, "down" => 0x28, "printscreen" or "prtsc" or "printscr" or "snapshot" => 0x2C,
            "insert" or "ins" => 0x2D, "delete" or "del" => 0x2E, "lwin" or "win" => 0x5B, "rwin" => 0x5C,
            "apps" or "menu" => 0x5D, "multiply" or "numpad*" => 0x6A, "add" or "numpad+" => 0x6B,
            "subtract" or "numpad-" => 0x6D, "decimal" or "numpad." => 0x6E, "divide" or "numpad/" => 0x6F,
            "numlock" => 0x90, "scrolllock" => 0x91, "browserback" => 0xA6, "browserforward" => 0xA7,
            "browserrefresh" => 0xA8, "volumeup" => 0xAF,
            "volumedown" => 0xAE, "volumemute" => 0xAD, "media next" or "medianext" => 0xB0,
            "media prev" or "mediaprev" => 0xB1, "media stop" or "mediastop" => 0xB2, "media play" or "mediaplay" => 0xB3,
            "lshift" or "shift" => 0xA0, "rshift" => 0xA1, "lctrl" or "ctrl" or "control" => 0xA2, "rctrl" => 0xA3,
            "lalt" or "alt" => 0xA4, "ralt" => 0xA5, ";" or "semicolon" => 0xBA, "=" or "equal" or "plus" => 0xBB,
            "," or "comma" => 0xBC, "-" or "minus" => 0xBD, "." or "period" => 0xBE, "/" or "slash" => 0xBF,
            "`" or "grave" or "backtick" => 0xC0, "[" or "lbracket" => 0xDB, "\\" or "backslash" => 0xDC,
            "]" or "rbracket" => 0xDD, "'" or "quote" => 0xDE,
            _ => throw new FormatException($"Unknown key '{name}'.")
        };
    }

    public static (uint Modifiers, uint Key) ParseCombo(string combo)
    {
        uint mods = 0, key = 0;
        foreach (var part in combo.Split('+'))
        {
            switch (part.Trim().ToLowerInvariant())
            {
                case "ctrl": case "control": case "lctrl": case "rctrl": mods |= 1; break;
                case "alt": case "lalt": case "ralt": mods |= 2; break;
                case "shift": case "lshift": case "rshift": mods |= 4; break;
                case "win": case "lwin": case "rwin": case "super": mods |= 8; break;
                default: if (key != 0) throw new FormatException($"Only one non-modifier key is allowed in '{combo}'."); key = ParseKey(part); break;
            }
        }
        if (key == 0) throw new FormatException($"Shortcut '{combo}' needs a key.");
        return (mods, key);
    }
}
