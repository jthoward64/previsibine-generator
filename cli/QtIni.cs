// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Globalization;
using System.Text;

namespace Pvb;

/// <summary>Single values of an INI file that QSettings of Qt wrote, as <c>section/key</c>. Lists are not parted.</summary>
public sealed class QtIni
{
    private const string Bytes = "@ByteArray(";

    private readonly Dictionary<string, string> _values = new(StringComparer.OrdinalIgnoreCase);

    public QtIni(IEnumerable<string> lines)
    {
        var section = "General";
        foreach (var line in lines.Select(l => l.Trim()).Where(l => l.Length > 0 && l[0] is not (';' or '#')))
        {
            if (line[0] == '[' && line.IndexOf(']') is > 0 and var end)
            {
                section = line[1..end].Trim();
            }
            else if (line.IndexOf('=') is > 0 and var equals)
            {
                _values[$"{section}/{line[..equals].Trim()}"] = Value(line[(equals + 1)..].Trim());
            }
        }
    }

    public string? Get(string key) => _values.TryGetValue(key, out var value) && value.Length > 0 ? value : null;

    private static string Value(string raw)
    {
        var text = new StringBuilder();
        for (var i = 0; i < raw.Length; i++)
        {
            if (raw[i] == '"')
            {
                continue;
            }
            if (raw[i] != '\\' || ++i == raw.Length)
            {
                text.Append(i < raw.Length ? raw[i] : "");
                continue;
            }
            if (raw[i] is 'x' or (>= '0' and <= '7'))
            {
                var hex = raw[i] == 'x';
                var from = hex ? i + 1 : i;
                var to = from;
                while (to < raw.Length && (hex ? char.IsAsciiHexDigit(raw[to]) : raw[to] is >= '0' and <= '7'))
                {
                    to++;
                }
                var code = 0;
                foreach (var digit in raw.AsSpan(from, to - from))
                {
                    code = (code * (hex ? 16 : 8)) + int.Parse([digit], NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture);
                }
                text.Append((char)code);
                i = to - 1;
                continue;
            }
            text.Append(raw[i] switch { 'a' => '\a', 'b' => '\b', 'f' => '\f', 'n' => '\n', 'r' => '\r', 't' => '\t', 'v' => '\v', var c => c });
        }
        var value = text.ToString();
        if (!value.StartsWith(Bytes, StringComparison.Ordinal) || !value.EndsWith(')'))
        {
            return value;
        }
        // each character is a byte of UTF-8
        var bytes = value[Bytes.Length..^1];
        return bytes.Any(c => c > 0xFF) ? bytes : Encoding.UTF8.GetString(Encoding.Latin1.GetBytes(bytes));
    }
}
