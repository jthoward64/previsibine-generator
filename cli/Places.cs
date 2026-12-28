// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Buffers.Binary;
using System.Text;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The top byte of form ids in the running game, which XPRI is compared with as it is written.</summary>
public sealed class Places
{
    private const int Header = 24;

    private readonly Dictionary<ModKey, byte> _full;

    public Places(World world) =>
        _full = world.Mods.Select(m => m.ModKey).Where(m => !world.Light.Contains(m)).Select((m, i) => (m, i)).ToDictionary(m => m.m, m => checked((byte)m.i));

    /// <summary>That of no loaded plugin for a light one: the tome has its references by other ids, and the game draws no listed
    /// reference that the tome does not have.</summary>
    private byte Of(ModKey plugin) => _full.TryGetValue(plugin, out var place) ? place : checked((byte)_full.Count);

    /// <summary>Changes the form ids of every XPRI of a plugin from places among its masters to those in the game. Its cells
    /// must not be compressed.</summary>
    public void Put(Span<byte> plugin, IReadOnlyList<ModKey> masters)
    {
        var places = masters.Select(Of).ToArray();
        for (var at = 0; at < plugin.Length;)
        {
            var size = Header + (int)BinaryPrimitives.ReadUInt32LittleEndian(plugin[(at + 4)..]);
            if (Is(plugin[at..], "GRUP"))
            {
                // its size counts the header, and what it holds is next
                at += Header;
                continue;
            }
            if (Is(plugin[at..], "CELL"))
            {
                PutCell(plugin[(at + Header)..(at + size)], places);
            }
            at += size;
        }
    }

    private static void PutCell(Span<byte> fields, byte[] places)
    {
        int? large = null;
        for (var at = 0; at < fields.Length;)
        {
            var size = large ?? BinaryPrimitives.ReadUInt16LittleEndian(fields[(at + 4)..]);
            var content = fields.Slice(at + 6, size);
            large = Is(fields[at..], "XXXX") ? BinaryPrimitives.ReadInt32LittleEndian(content) : null;
            if (Is(fields[at..], "XPRI"))
            {
                for (var top = 3; top < content.Length; top += 4)
                {
                    content[top] = places[content[top]];
                }
            }
            at += 6 + size;
        }
    }

    private static bool Is(ReadOnlySpan<byte> at, string name) => Encoding.ASCII.GetString(at[..4]) == name;
}
