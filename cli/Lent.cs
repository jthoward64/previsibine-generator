// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace Pvb;

/// <summary>A file's bytes at an address until it is disposed: a large file's mapped, so that the system can drop them from memory,
/// others out of the runtime's heap, which would keep them longer.</summary>
public sealed unsafe class Lent : IDisposable
{
    private const long Large = 1 << 20;

    private readonly MemoryMappedFile? _map;
    private readonly MemoryMappedViewAccessor? _view;

    /// <summary>Of <paramref name="length"/> bytes that <paramref name="fill"/> writes.</summary>
    public Lent(int length, Filler fill)
    {
        Ptr = (byte*)NativeMemory.Alloc((nuint)length);
        Len = (nuint)length;
        try
        {
            fill(new Span<byte>(Ptr, length));
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    private Lent(SafeFileHandle file, long length)
    {
        _map = MemoryMappedFile.CreateFromFile(file, null, 0, MemoryMappedFileAccess.Read, HandleInheritability.None, leaveOpen: false);
        _view = _map.CreateViewAccessor(0, length, MemoryMappedFileAccess.Read);
        byte* at = null;
        _view.SafeMemoryMappedViewHandle.AcquirePointer(ref at);
        Ptr = at + _view.PointerOffset;
        Len = (nuint)length;
    }

    public delegate void Filler(Span<byte> to);

    public byte* Ptr { get; }

    public nuint Len { get; }

    public static Lent File(string path)
    {
        var file = System.IO.File.OpenHandle(path);
        // of the open file: a link's own length is that of the path in it
        var length = RandomAccess.GetLength(file);
        if (length >= Large)
        {
            return new(file, length);
        }
        using (file)
        {
            return new((int)length, to => ReadExactly(file, to, 0));
        }
    }

    /// <summary>Fills <paramref name="to"/> from <paramref name="offset"/> of <paramref name="file"/> on.</summary>
    public static void ReadExactly(SafeFileHandle file, Span<byte> to, long offset)
    {
        while (to.Length > 0)
        {
            var read = RandomAccess.Read(file, to, offset);
            if (read == 0)
            {
                throw new EndOfStreamException("a file ends early");
            }
            to = to[read..];
            offset += read;
        }
    }

    public void Dispose()
    {
        if (_view is null)
        {
            NativeMemory.Free(Ptr);
            return;
        }
        _view.SafeMemoryMappedViewHandle.ReleasePointer();
        _view.Dispose();
        _map?.Dispose();
    }
}
