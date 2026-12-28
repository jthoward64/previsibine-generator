// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Runtime.CompilerServices;
using System.Text.Json;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

public static class Program
{
    public static int Main(string[] args)
    {
        try
        {
            return Run(Arguments.Parse(args));
        }
        catch (Exception e) when (e is PvbException or IOException or UnauthorizedAccessException or JsonException or DllNotFoundException)
        {
            Console.Error.WriteLine($"pvb: {e.Message}");
            return 1;
        }
    }

    private static int Run(Arguments arguments)
    {
        if (arguments.Help)
        {
            Console.WriteLine(Arguments.Usage);
            Console.WriteLine(LoadOrder.Description);
            return 0;
        }
        if (arguments.ListOptions)
        {
            foreach (var (name, value) in Native.Options())
            {
                Console.WriteLine($"{name} = {value}");
            }
            return 0;
        }
        Native.Check(arguments.Settings);
        var data = arguments.Data ?? throw new PvbException("--data is missing; see --help");
        using var arena = new Arena();
        if (Prepare(arena, data, arguments) is { } job)
        {
            // the load order is most of what is in memory by now
            GC.Collect(2, GCCollectionMode.Aggressive, blocking: true, compacting: true);
            Build(arena, job, data, arguments);
        }
        return 0;
    }

    /// <summary>What <see cref="Build"/> needs, with nothing of the load order it was read from.</summary>
    private sealed record Job(PvbCell[] Cells, Patch Patch, Forms Forms, IReadOnlyList<ModKey> LoadOrder, IReadOnlyList<FormKey> Installed, int Interiors, int Clusters);

    /// <summary>Null when there is nothing to build but only to print. A method of its own so that what it reads can be freed after it.</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static Job? Prepare(Arena arena, string data, Arguments arguments)
    {
        var (mods, installed) = LoadOrder.Open(data, arguments.PluginsTxt, arguments.Plugin);
        try
        {
            var world = new World(mods);
            var faults = arguments.Check || arguments.OnlyBroken ? FaultsOf(world, data, arguments, installed) : null;
            var selection = Selection.Of(world, arguments, arguments.OnlyBroken ? faults!.Keys.ToHashSet() : null);
            selection.LeftOut.ForEach(l => Console.Error.WriteLine($"left out: {l}"));
            if (selection is { Interiors.Count: 0, Clusters.Count: 0 })
            {
                throw new PvbException("nothing to build");
            }
            if (arguments.Check)
            {
                Print(selection, faults!);
                return null;
            }
            if (arguments.DryRun)
            {
                Print(mods.Select(m => m.ModKey), selection);
                return null;
            }
            if (arguments.Out is null)
            {
                throw new PvbException("--out is missing; see --help");
            }
            var (cells, patch, forms) = LayOut(arena, world, selection, arguments);
            return new Job(cells, patch, forms, mods.Select(m => m.ModKey).ToList(), installed, selection.Interiors.Count, selection.Clusters.Count);
        }
        finally
        {
            mods.ForEach(m => m.Dispose());
        }
    }

    private static Dictionary<FormKey, List<Fault>> FaultsOf(World world, string data, Arguments arguments, IReadOnlyList<FormKey> installed)
    {
        using var files = new AssetFiles(data, world.Mods.Select(m => m.ModKey), arguments.Plugin, installed);
        var faults = new Faults(world, files);
        return world.Interiors.Values.Concat(world.Worldspaces.Values.SelectMany(w => w.Cells.Values)).AsParallel()
            .Select(c => (c.Key, Faults: faults.Of(c))).Where(c => c.Faults.Count > 0).ToDictionary(c => c.Key, c => c.Faults);
    }

    private static void Print(Selection selection, Dictionary<FormKey, List<Fault>> faults)
    {
        var broken = selection.Cells().Where(c => c.Built && faults.ContainsKey(c.Cell.Key)).Select(c => c.Cell).ToList();
        foreach (var cell in broken)
        {
            var at = cell.Worldspace is { } world ? $"{world.Winner.EditorID} {cell.Grid.X},{cell.Grid.Y} " : "";
            foreach (var fault in faults[cell.Key])
            {
                Console.WriteLine($"{at}{cell}: {fault.Plugin} {fault.What}");
            }
        }
        Console.WriteLine($"{broken.Count} cells do not work");
        foreach (var plugin in broken.SelectMany(c => faults[c.Key].Select(f => f.Plugin).Distinct()).CountBy(p => p).OrderByDescending(p => p.Value))
        {
            Console.WriteLine($"  {plugin.Value} for {plugin.Key}");
        }
    }

    private static void Print(IEnumerable<ModKey> plugins, Selection selection)
    {
        Console.WriteLine("load order:");
        foreach (var plugin in plugins)
        {
            Console.WriteLine($"  {plugin}");
        }
        Console.WriteLine($"{selection.Interiors.Count} interiors:");
        selection.Interiors.ForEach(c => Console.WriteLine($"  {c}"));
        Console.WriteLine($"{selection.Clusters.Count} exterior clusters:");
        selection.Clusters.ForEach(c => Console.WriteLine($"  {c.World.Winner.EditorID} {c.Centre.X},{c.Centre.Y}"));
    }

    /// <summary>The cells as the library takes them.</summary>
    private static (PvbCell[] Laid, Patch Patch, Forms Forms) LayOut(Arena arena, World world, Selection selection, Arguments arguments)
    {
        var chosen = selection.Cells().ToList();
        Console.Error.WriteLine($"reading {chosen.Count} cells, {chosen.Count(c => c.Built)} to build");
        var cells = new CellReader(world).Read(chosen.Select(c => c.Cell));
        var patch = new Patch(arguments.Plugin, world, chosen.Where(c => c.Built), Dates.Of(DateTime.Today), arguments.LoadOrderIds ? new Places(world) : null);
        foreach (var kept in patch.Kept.GroupBy(k => (k.Of, k.LostTo)))
        {
            Console.Error.WriteLine($"kept {kept.Count()} cell edits of {kept.Key.Of} that {kept.Key.LostTo} loses: {string.Join(", ", kept.Select(k => k.Field).Distinct())}");
        }
        var named = cells.Zip(chosen, (c, by) => c.Named(by.Precombine)).SelectMany(k => k).Select(k => k.ModKey).Concat(patch.Plugins).ToHashSet();
        // the game compares XPRI by place, and with all of these a master of the game has the same in the patch
        var forms = new Forms(world.Mods.Select(m => m.ModKey).Where(m => named.Contains(m) || LoadOrder.Fixed.Contains(m)).ToList());
        if (named.Except(forms.Masters).ToList() is { Count: > 0 } absent)
        {
            throw new PvbException($"records name plugins that are not loaded: {string.Join(", ", absent)}");
        }
        var layout = new CellLayout(arena, forms);
        return (cells.Zip(chosen, layout.Cell).ToArray(), patch, forms);
    }

    private static unsafe void Build(Arena arena, Job job, string data, Arguments arguments)
    {
        var (output, patch, forms) = (arguments.Out!, job.Patch, job.Forms);
        using var files = new AssetFiles(data, job.LoadOrder, arguments.Plugin, job.Installed);
        Console.Error.WriteLine($"building {job.Interiors} interiors and {job.Clusters} exterior clusters");
        // what the library knows an earlier run by
        var state = $"{arguments.Plugin.FileName}.tomes";
        var known = Path.Combine(output, state);
        var previous = !arguments.Rebuild && File.Exists(known) ? File.ReadAllBytes(known) : null;
        using var folder = new OutputFolder(output, arguments.Plugin);
        nuint kept = 0;
        Native.Run(arena, arguments.Plugin.FileName, job.Cells, files, folder, arguments.Settings, previous, made =>
        {
            for (nuint i = 0; i < made->CellCount; i++)
            {
                patch.Take(made->Cells + i, forms);
            }
            folder.Write(state, new ReadOnlySpan<byte>(made->State, checked((int)made->StateLen)));
            kept = made->KeptCount;
        });
        patch.Write(folder.PathOf(arguments.Plugin.FileName), forms);
        // less the patch and the state
        Console.Error.WriteLine($"{folder.Finish(arguments.Plugin.FileName) - 2} files and {arguments.Plugin} in {output}; {kept} files there are unchanged");
        foreach (var loose in new[] { Path.Combine("meshes", "precombined"), "vis" }.Select(f => Path.Combine(output, f)).Where(Directory.Exists))
        {
            Console.Error.WriteLine($"{loose}: the game takes loose files over those in the archive; delete those of an earlier build");
        }
    }
}
