// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Runtime.InteropServices;
using System.Text;

namespace Pvb;

// The structs of crates/previsibine-ffi/include/pvb.h, field for field; its bool is a byte.

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbStr
{
    public byte* Ptr;
    public nuint Len;

    public override readonly string ToString() => Encoding.UTF8.GetString(Ptr, checked((int)Len));
}

public enum PvbKind : uint
{
    Static = 0,
    StaticCollection = 1,
    Furniture = 2,
    Other = 3,
    Door = 4,
}

[Flags]
public enum PvbFacts : uint
{
    None = 0,
    EnableParent = 1,
    Attach = 2,
    Emittance = 4,
    LocationRefType = 8,
    Scripted = 16,
    Workshop = 32,
    LoadDoor = 64,
}

[StructLayout(LayoutKind.Sequential)]
public struct PvbSubstitution
{
    public PvbStr From;
    public PvbStr To;
    public float Remap;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbPlacement
{
    public fixed float Pos[3];
    public fixed float Rot[3];
    public float Scale;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbPart
{
    public PvbStr Model;
    public PvbSubstitution* Swap;
    public nuint SwapCount;
    public float Remap;
    public PvbPlacement* Placements;
    public nuint PlacementCount;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbRef
{
    public uint FormId;
    public PvbKind Kind;
    public PvbStr Model;
    public PvbSubstitution* Swap;
    public nuint SwapCount;
    public float Remap;
    public fixed float Leaf[2];
    public fixed float Pos[3];
    public fixed float Rot[3];
    public float Scale;
    public fixed float Obnd[6];
    public uint RefFlags;
    public uint BaseFlags;
    public PvbFacts Facts;
    public uint* Linked;
    public nuint LinkedCount;
    public uint Room;
    public PvbPart* Parts;
    public nuint PartCount;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbMarker
{
    public uint FormId;
    public byte Portal;
    public byte Master;
    public fixed float Pos[3];
    public fixed float Rot[3];
    public float Scale;
    public fixed float HalfExtents[3];
    public uint* Linked;
    public nuint LinkedCount;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbCell
{
    public uint FormId;
    public PvbStr Plugin;
    public byte Exterior;
    public uint WorldspaceId;
    public PvbStr WorldspacePlugin;
    public int GridX;
    public int GridY;
    public sbyte* LandDeltas;
    public uint LandId;
    public float LandOffset;
    public float DefaultLand;
    public PvbMarker* Markers;
    public nuint MarkerCount;
    public PvbRef* Refs;
    public nuint RefCount;
    public uint* Physics;
    public nuint PhysicsCount;
    public uint* Combined;
    public nuint CombinedCount;
    public byte Precombine;
    public byte Previs;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbBytes
{
    public byte* Ptr;
    public nuint Len;
    public void* Handle;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbAssets
{
    public void* Ctx;
    public delegate* unmanaged[Cdecl]<void*, PvbStr, PvbBytes*, byte> Read;
    public delegate* unmanaged[Cdecl]<void*, PvbBytes, void> Release;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbPrevious
{
    public byte* State;
    public nuint StateLen;
    public PvbAssets Output;
}

[StructLayout(LayoutKind.Sequential)]
public struct PvbOption
{
    public PvbStr Name;
    public PvbStr Value;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbFile
{
    public PvbStr Path;
    public byte* Data;
    public nuint Len;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbSink
{
    public void* Ctx;
    public delegate* unmanaged[Cdecl]<void*, PvbFile, byte> Write;
    public PvbAssets Written;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbMesh
{
    public uint Key;
    public uint* Refs;
    public nuint RefCount;
}

[StructLayout(LayoutKind.Sequential)]
public struct PvbApart
{
    public uint FormId;
    public PvbStr Why;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbCellOut
{
    public uint FormId;
    public byte HasCombined;
    public PvbMesh* Meshes;
    public nuint MeshCount;
    public PvbApart* Apart;
    public nuint ApartCount;
    public byte HasPhysics;
    public uint* Physics;
    public nuint PhysicsCount;
    public byte HasTomeOf;
    public uint InTomeOf;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbOutput
{
    public PvbCellOut* Cells;
    public nuint CellCount;
    public PvbStr* Kept;
    public nuint KeptCount;
    public byte* State;
    public nuint StateLen;
}

/// <summary>The functions of the native library, <c>libpvb.so</c> or <c>pvb.dll</c> in the <c>native</c> folder beside this program.</summary>
public static unsafe partial class Native
{
    private const string Library = "pvb";

    static Native() => NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (_, _, _) =>
        NativeLibrary.Load(Path.Combine(AppContext.BaseDirectory, "native", OperatingSystem.IsWindows() ? "pvb.dll" : "libpvb.so")));

    /// <summary>Runs the library over what <paramref name="arena"/> holds, its files written to <paramref name="output"/> as they
    /// are finished, and hands what it says of the cells to <paramref name="take"/>, after which that is freed. What
    /// an earlier run left there that would come out the same is not made again, by its state <paramref name="previous"/>.</summary>
    public static void Run(Arena arena, string plugin, ReadOnlySpan<PvbCell> cells, AssetFiles files, OutputFolder output, IReadOnlyList<KeyValuePair<string, string>> options, byte[]? previous, OutputTaker take)
    {
        var settings = options.Select(o => new PvbOption { Name = arena.Text(o.Key), Value = arena.Text(o.Value) }).ToArray();
        var handle = GCHandle.Alloc(new Source(files.Read, files.Fail));
        // a tome that cannot be read is built again
        var before = GCHandle.Alloc(new Source(output.ReadOld, _ => { }));
        var into = GCHandle.Alloc(output);
        var back = GCHandle.Alloc(new Source(output.Read, output.Fail));
        try
        {
            var sink = new PvbSink { Ctx = (void*)GCHandle.ToIntPtr(into), Write = &Write, Written = Assets(back) };
            var assets = Assets(handle);
            var left = new PvbPrevious { State = arena.Array<byte>(previous), StateLen = (nuint)(previous?.Length ?? 0), Output = Assets(before) };
            void* result = null;
            void* error = null;
            if (pvb_run(arena.Text(plugin), arena.Array(cells), (nuint)cells.Length, &assets, &sink, arena.Array<PvbOption>(settings), (nuint)settings.Length, previous is null ? null : &left, &result, &error) == 0)
            {
                var why = pvb_error_message(error).ToString();
                pvb_error_free(error);
                throw new PvbException((files.Failure ?? output.Failure) is { } failed ? $"{why} ({failed.Message})" : why);
            }
            try
            {
                if (files.Failure is { } failed)
                {
                    throw new PvbException($"a game file could not be read: {failed.Message}", failed);
                }
                take(pvb_result_output(result));
            }
            finally
            {
                pvb_result_free(result);
            }
        }
        finally
        {
            into.Free();
            handle.Free();
            before.Free();
            back.Free();
        }
    }

    /// <summary>What the library reads files through, and what is told of a read that threw.</summary>
    private sealed record Source(Func<string, Lent?> Read, Action<Exception> Fail);

    private static PvbAssets Assets(GCHandle source) => new() { Ctx = (void*)GCHandle.ToIntPtr(source), Read = &Read, Release = &Release };

    public delegate void OutputTaker(PvbOutput* output);

    /// <summary>Throws for an option the library does not know or a value that does not fit it.</summary>
    public static void Check(IReadOnlyList<KeyValuePair<string, string>> options)
    {
        using var arena = new Arena();
        var settings = options.Select(o => new PvbOption { Name = arena.Text(o.Key), Value = arena.Text(o.Value) }).ToArray();
        void* error = null;
        if (pvb_options_check(arena.Array<PvbOption>(settings), (nuint)settings.Length, &error) == 0)
        {
            var why = pvb_error_message(error).ToString();
            pvb_error_free(error);
            throw new PvbException(why);
        }
    }

    /// <summary>Whether a run may put a reference in a combined mesh, by its kind, flags, facts and linked keywords alone.</summary>
    public static bool IsCombinable(PvbKind kind, uint refFlags, uint baseFlags, PvbFacts facts, ReadOnlySpan<uint> linked)
    {
        fixed (uint* keywords = linked)
        {
            var reference = new PvbRef { Kind = kind, RefFlags = refFlags, BaseFlags = baseFlags, Facts = facts, Linked = keywords, LinkedCount = (nuint)linked.Length };
            return pvb_ref_combinable(&reference) != 0;
        }
    }

    /// <summary>Every option with its default.</summary>
    public static IReadOnlyList<KeyValuePair<string, string>> Options()
    {
        nuint count;
        var options = pvb_options(&count);
        return new ReadOnlySpan<PvbOption>(options, checked((int)count)).ToArray().Select(o => KeyValuePair.Create(o.Name.ToString(), o.Value.ToString())).ToList();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvCdecl)])]
    private static byte Read(void* ctx, PvbStr path, PvbBytes* to)
    {
        var files = (Source)GCHandle.FromIntPtr((nint)ctx).Target!;
        try
        {
            if (files.Read(path.ToString()) is not { } file)
            {
                return 0;
            }
            *to = new PvbBytes { Ptr = file.Ptr, Len = file.Len, Handle = (void*)GCHandle.ToIntPtr(GCHandle.Alloc(file)) };
            return 1;
        }
        catch (Exception e)
        {
            // must not unwind into the library
            files.Fail(e);
            return 0;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvCdecl)])]
    private static void Release(void* ctx, PvbBytes bytes)
    {
        var handle = GCHandle.FromIntPtr((nint)bytes.Handle);
        ((Lent)handle.Target!).Dispose();
        handle.Free();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvCdecl)])]
    private static byte Write(void* ctx, PvbFile file)
    {
        var output = (OutputFolder)GCHandle.FromIntPtr((nint)ctx).Target!;
        try
        {
            output.Write(file.Path.ToString(), new ReadOnlySpan<byte>(file.Data, checked((int)file.Len)));
            return 1;
        }
        catch (Exception e)
        {
            // must not unwind into the library
            output.Fail(e);
            return 0;
        }
    }

    [LibraryImport(Library)]
    private static partial byte pvb_run(PvbStr plugin, PvbCell* cells, nuint cellCount, PvbAssets* assets, PvbSink* files, PvbOption* options, nuint optionCount, PvbPrevious* previous, void** result, void** error);

    [LibraryImport(Library)]
    private static partial byte pvb_ref_combinable(PvbRef* reference);

    [LibraryImport(Library)]
    private static partial PvbOption* pvb_options(nuint* count);

    [LibraryImport(Library)]
    private static partial byte pvb_options_check(PvbOption* options, nuint optionCount, void** error);

    [LibraryImport(Library)]
    private static partial PvbOutput* pvb_result_output(void* result);

    [LibraryImport(Library)]
    private static partial void pvb_result_free(void* result);

    [LibraryImport(Library)]
    private static partial PvbStr pvb_error_message(void* error);

    [LibraryImport(Library)]
    private static partial void pvb_error_free(void* error);
}

/// <summary>Unmanaged memory that lives until the arena is disposed.</summary>
public sealed unsafe class Arena : IDisposable
{
    private readonly List<nint> _blocks = [];
    private readonly Dictionary<string, PvbStr> _texts = [];

    public T* Array<T>(ReadOnlySpan<T> items)
        where T : unmanaged
    {
        if (items.IsEmpty)
        {
            return null;
        }
        var at = (T*)NativeMemory.Alloc((nuint)items.Length, (nuint)sizeof(T));
        _blocks.Add((nint)at);
        items.CopyTo(new Span<T>(at, items.Length));
        return at;
    }

    public PvbStr Text(string text)
    {
        if (!_texts.TryGetValue(text, out var made))
        {
            var bytes = Encoding.UTF8.GetBytes(text);
            _texts[text] = made = new PvbStr { Ptr = Array<byte>(bytes), Len = (nuint)bytes.Length };
        }
        return made;
    }

    public void Dispose()
    {
        _blocks.ForEach(b => NativeMemory.Free((void*)b));
        _blocks.Clear();
        _texts.Clear();
    }
}

/// <summary>What the user is told, without a stack trace.</summary>
public sealed class PvbException(string message, Exception? inner = null) : Exception(message, inner);
