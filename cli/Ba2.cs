// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.IO.Compression;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Pvb;

/// <summary>A general (GNRL) or texture (DX10) BA2 archive, a texture read as a DDS file. Safe to read from many threads.
/// Mutagen 0.55 gives the packed files of version 8 archives as they are packed, and no textures.</summary>
public sealed class Ba2 : IDisposable
{
    private readonly SafeFileHandle _file;

    public Ba2(string path)
    {
        _file = File.OpenHandle(path);
        try
        {
            using var reader = new BinaryReader(new BufferedStream(new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read), 1 << 16), Encoding.UTF8);
            Files = ReadIndex(reader, path);
        }
        catch (EndOfStreamException)
        {
            _file.Dispose();
            throw new PvbException($"{path}: a truncated archive");
        }
        catch
        {
            _file.Dispose();
            throw;
        }
    }

    public IReadOnlyList<Entry> Files { get; }

    public byte[] Read(Entry entry)
    {
        var bytes = new byte[entry.Header.Length + entry.Chunks.Sum(c => (long)c.Size)];
        entry.Header.CopyTo(bytes, 0);
        var at = entry.Header.Length;
        foreach (var chunk in entry.Chunks)
        {
            var to = bytes.AsSpan(at, checked((int)chunk.Size));
            if (chunk.Packed == 0)
            {
                ReadExactly(to, chunk.Offset);
            }
            else
            {
                var packed = new byte[chunk.Packed];
                ReadExactly(packed, chunk.Offset);
                using var inflate = new ZLibStream(new MemoryStream(packed), CompressionMode.Decompress);
                inflate.ReadExactly(to);
            }
            at += to.Length;
        }
        return bytes;
    }

    public void Dispose() => _file.Dispose();

    private void ReadExactly(Span<byte> to, long offset)
    {
        while (to.Length > 0)
        {
            var read = RandomAccess.Read(_file, to, offset);
            if (read == 0)
            {
                throw new EndOfStreamException("an archive ends within a file");
            }
            to = to[read..];
            offset += read;
        }
    }

    private static List<Entry> ReadIndex(BinaryReader reader, string path)
    {
        var magic = Encoding.ASCII.GetString(reader.ReadBytes(4));
        var version = reader.ReadUInt32();
        var format = Encoding.ASCII.GetString(reader.ReadBytes(4));
        var count = reader.ReadInt32();
        var names = reader.ReadInt64();
        // later versions are other games'
        if (magic != "BTDX" || version is not (1 or 7 or 8) || format is not ("GNRL" or "DX10"))
        {
            throw new PvbException($"{path}: not a Fallout 4 archive");
        }
        var records = new (byte[] Header, Chunk[] Chunks)[count];
        for (var i = 0; i < count; i++)
        {
            // hashes of the path
            reader.ReadBytes(13);
            var chunks = new Chunk[reader.ReadByte()];
            reader.ReadUInt16();
            byte[] header = [];
            if (format == "DX10")
            {
                var (height, width, mips, dxgi, cube) = (reader.ReadUInt16(), reader.ReadUInt16(), reader.ReadByte(), reader.ReadByte(), (reader.ReadUInt16() & 1) != 0);
                header = DdsHeader(width, height, mips, dxgi, cube);
            }
            for (var c = 0; c < chunks.Length; c++)
            {
                chunks[c] = new Chunk(reader.ReadInt64(), reader.ReadUInt32(), reader.ReadUInt32());
                // a texture's first and last mip, and an end mark
                reader.ReadBytes(format == "DX10" ? 8 : 4);
            }
            records[i] = (header, chunks);
        }
        reader.BaseStream.Position = names;
        return [.. records.Select(r => new Entry(Encoding.UTF8.GetString(reader.ReadBytes(reader.ReadUInt16())), r.Header, r.Chunks))];
    }

    private static byte[] DdsHeader(uint width, uint height, uint mips, uint format, bool cube)
    {
        uint[] words =
        [
            // magic, size, flags (caps, height, width, pixel format, mips), height, width, pitch, depth, mips, unused
            0x20534444, 124, 0x2_1007, height, width, 0, 0, mips, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // pixel format: size, flags (four CC), "DX10", masks
            32, 4, 0x30315844, 0, 0, 0, 0, 0,
            // caps (texture, mips, complex), caps 2 (cube, all faces), unused
            0x40_1008, cube ? 0xFE00u : 0, 0, 0, 0,
            // format, dimension (2D), flags (cube), array size, alpha mode
            format, 3, cube ? 4u : 0, 1, 0,
        ];
        var bytes = new byte[words.Length * sizeof(uint)];
        Buffer.BlockCopy(words, 0, bytes, 0, bytes.Length);
        return bytes;
    }

    public sealed record Entry(string Path, byte[] Header, Chunk[] Chunks);

    /// <summary>Part of a file: <paramref name="Packed"/> bytes of zlib, or 0 when it is stored.</summary>
    public readonly record struct Chunk(long Offset, uint Packed, uint Size);
}
