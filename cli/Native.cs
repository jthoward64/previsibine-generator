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
    public int AlphaCutoff;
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
    public float Threshold;
    public PvbMarker* Markers;
    public nuint MarkerCount;
    public byte Whole;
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
    public byte* Notes;
    public nuint NotesLen;
    public PvbAssets Output;
    public byte SameSources;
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
    public delegate* unmanaged[Cdecl]<void*, byte*, nuint, byte> Note;
    public delegate* unmanaged[Cdecl]<void*, PvbStr, void> Kept;
    public PvbAssets Written;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbHost
{
    public void* Ctx;
    public delegate* unmanaged[Cdecl]<void*, byte> GoOn;
    public PvbStr* Plugins;
    public nuint PluginCount;
    public PvbStr* Geometry;
    public nuint GeometryCount;
    public delegate* unmanaged[Cdecl]<void*, nuint, uint, byte> Later;
    public ulong GpuSpare;
}

[StructLayout(LayoutKind.Sequential)]
public unsafe struct PvbPatch
{
    public PvbStr Plugin;
    public PvbCell* Cells;
    public nuint CellCount;
    public PvbSink Files;
    public PvbPrevious* Previous;
    public uint* First;
    public nuint FirstCount;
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

    // what pvb_interface gives for the structs and functions here
    private const uint Interface = 0x4E5FF336;

    static Native() => NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (_, assembly, _) =>
    {
        var path = OperatingSystem.IsWindows() ? "native/pvb.dll" : "native/libpvb.so";
        var library = NativeLibrary.Load(path, assembly, null);
        if (!NativeLibrary.TryGetExport(library, "pvb_interface", out var number) || ((delegate* unmanaged<uint>)number)() != Interface)
        {
            throw new PvbException($"{path} is of another version than this program: unpack all files of one release into an empty folder");
        }
        return library;
    });

    /// <summary>What to build of a patch, in memory of an arena, and where its files go as they are finished. What an earlier run left there
    /// that would come out the same is not made again, by its state <paramref name="Previous"/> and the notes of the output folder.</summary>
    public sealed record Order(string Plugin, PvbCell[] Cells, OutputFolder Output, byte[] Previous);

    /// <summary>Runs the library over <paramref name="orders"/>, whose cells <paramref name="arena"/> holds, and hands what it says of each to
    /// <paramref name="take"/>, by its number, after which that is freed.</summary>
    public static void Run(Arena arena, IReadOnlyList<Order> orders, AssetFiles files, IReadOnlyList<KeyValuePair<string, string>> options, OutputTaker take)
    {
        var settings = options.Select(o => new PvbOption { Name = arena.Text(o.Key), Value = arena.Text(o.Value) }).ToArray();
        var handles = new List<GCHandle>();
        void* Hold(object target)
        {
            handles.Add(GCHandle.Alloc(target));
            return (void*)GCHandle.ToIntPtr(handles[^1]);
        }
        PvbAssets Assets(Source source) => new() { Ctx = Hold(source), Read = &Read, Release = &Release };
        try
        {
            var assets = Assets(new Source(files.Read, files.Fail));
            var patches = orders.Select(o => new PvbPatch
            {
                Plugin = arena.Text(o.Plugin),
                Cells = arena.Array<PvbCell>(o.Cells),
                CellCount = (nuint)o.Cells.Length,
                Files = new PvbSink { Ctx = Hold(o.Output), Write = &Write, Note = &Note, Kept = &Kept, Written = Assets(new Source(o.Output.Read, o.Output.Fail)) },
                // a tome that cannot be read is built again
                Previous = arena.Array<PvbPrevious>([new PvbPrevious
                {
                    State = arena.Array<byte>(o.Previous),
                    StateLen = (nuint)o.Previous.Length,
                    Notes = arena.Array<byte>(o.Output.Notes),
                    NotesLen = (nuint)o.Output.Notes.Length,
                    Output = Assets(new Source(o.Output.ReadOld, _ => { })),
                }]),
            }).ToArray();
            var plugins = files.Plugins.Select(p => arena.Text(p.FileName)).ToArray();
            var host = new PvbHost { Plugins = arena.Array<PvbStr>(plugins), PluginCount = (nuint)plugins.Length };
            void* result = null;
            void* error = null;
            if (pvb_run(arena.Array<PvbPatch>(patches), (nuint)patches.Length, &assets, arena.Array<PvbOption>(settings), (nuint)settings.Length, &host, &result, &error) == 0)
            {
                var why = pvb_error_message(error).ToString();
                pvb_error_free(error);
                throw new PvbException((files.Failure ?? orders.Select(o => o.Output.Failure).FirstOrDefault(f => f is not null)) is { } failed ? $"{why} ({failed.Message})" : why);
            }
            try
            {
                if (files.Failure is { } failed)
                {
                    throw new PvbException($"a game file could not be read: {failed.Message}", failed);
                }
                for (var i = 0; i < orders.Count; i++)
                {
                    take(i, pvb_result_output(result, (nuint)i));
                }
            }
            finally
            {
                pvb_result_free(result);
            }
        }
        finally
        {
            handles.ForEach(h => h.Free());
        }
    }

    /// <summary>What the library reads files through, and what is told of a read that threw.</summary>
    private sealed record Source(Func<string, Lent?> Read, Action<Exception> Fail);

    public delegate void OutputTaker(int order, PvbOutput* output);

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
            output.Done?.Invoke(file.Path.ToString());
            return 1;
        }
        catch (Exception e)
        {
            // must not unwind into the library
            output.Fail(e);
            return 0;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvCdecl)])]
    private static byte Note(void* ctx, byte* data, nuint len)
    {
        var output = (OutputFolder)GCHandle.FromIntPtr((nint)ctx).Target!;
        try
        {
            output.Note(new ReadOnlySpan<byte>(data, checked((int)len)));
            return 1;
        }
        catch (Exception e)
        {
            // must not unwind into the library
            output.Fail(e);
            return 0;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvCdecl)])]
    private static void Kept(void* ctx, PvbStr path)
    {
        var output = (OutputFolder)GCHandle.FromIntPtr((nint)ctx).Target!;
        try
        {
            output.Done?.Invoke(path.ToString());
        }
        catch (Exception e)
        {
            // must not unwind into the library
            output.Fail(e);
        }
    }

    [LibraryImport(Library)]
    private static partial byte pvb_run(PvbPatch* patches, nuint patchCount, PvbAssets* assets, PvbOption* options, nuint optionCount, PvbHost* host, void** result, void** error);

    [LibraryImport(Library), SuppressGCTransition]
    private static partial byte pvb_ref_combinable(PvbRef* reference);

    [LibraryImport(Library)]
    private static partial PvbOption* pvb_options(nuint* count);

    [LibraryImport(Library)]
    private static partial byte pvb_options_check(PvbOption* options, nuint optionCount, void** error);

    [LibraryImport(Library)]
    private static partial PvbOutput* pvb_result_output(void* result, nuint patch);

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
