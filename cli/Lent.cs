// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;

namespace Pvb;

/// <summary>A file's bytes at an address until it is disposed: a large file's mapped, so that the system can drop them from memory.</summary>
public sealed unsafe class Lent : IDisposable
{
    private const long Large = 1 << 20;

    private readonly MemoryMappedFile? _map;
    private readonly MemoryMappedViewAccessor? _view;
    private GCHandle _pin;

    public Lent(byte[] bytes)
    {
        _pin = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        Ptr = (byte*)_pin.AddrOfPinnedObject();
        Len = (nuint)bytes.Length;
    }

    private Lent(string path, long length)
    {
        _map = MemoryMappedFile.CreateFromFile(System.IO.File.OpenHandle(path), null, 0, MemoryMappedFileAccess.Read, HandleInheritability.None, leaveOpen: false);
        _view = _map.CreateViewAccessor(0, length, MemoryMappedFileAccess.Read);
        byte* at = null;
        _view.SafeMemoryMappedViewHandle.AcquirePointer(ref at);
        Ptr = at + _view.PointerOffset;
        Len = (nuint)length;
    }

    public byte* Ptr { get; }

    public nuint Len { get; }

    public static Lent File(string path) => new FileInfo(path).Length is var length and >= Large ? new(path, length) : new(System.IO.File.ReadAllBytes(path));

    public void Dispose()
    {
        if (_pin.IsAllocated)
        {
            _pin.Free();
        }
        _view?.SafeMemoryMappedViewHandle.ReleasePointer();
        _view?.Dispose();
        _map?.Dispose();
    }
}
