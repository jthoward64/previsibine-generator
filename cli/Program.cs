// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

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
        var (mods, installed) = LoadOrder.Open(data, arguments.PluginsTxt, arguments.Plugin);
        try
        {
            var world = new World(mods);
            var selection = Selection.Of(world, arguments);
            selection.LeftOut.ForEach(l => Console.Error.WriteLine($"left out: {l}"));
            if (selection is { Interiors.Count: 0, Clusters.Count: 0 })
            {
                throw new PvbException("nothing to build");
            }
            if (arguments.DryRun)
            {
                Print(mods.Select(m => m.ModKey), selection);
                return 0;
            }
            var output = arguments.Out ?? throw new PvbException("--out is missing; see --help");
            Build(world, selection, data, output, arguments, installed);
            return 0;
        }
        finally
        {
            mods.ForEach(m => m.Dispose());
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

    private static unsafe void Build(World world, Selection selection, string data, string output, Arguments arguments, IReadOnlyList<FormKey> installed)
    {
        var chosen = selection.Cells().ToList();
        Console.Error.WriteLine($"reading {chosen.Count} cells, {chosen.Count(c => c.Built)} to build");
        var reader = new CellReader(world);
        var cells = reader.Read(chosen.Select(c => c.Cell)).Zip(chosen, (data, choice) => (Data: data, Choice: choice)).ToList();
        var patch = new Patch(arguments.Plugin, world, chosen.Where(c => c.Built).Select(c => c.Cell));

        var named = cells.SelectMany(c => c.Data.Forms()).Select(k => k.ModKey).Concat(patch.Plugins).ToHashSet();
        var loadOrder = world.Mods.Select(m => m.ModKey).ToList();
        var forms = new Forms(loadOrder.Where(named.Contains).ToList());
        if (named.Except(forms.Masters).ToList() is { Count: > 0 } absent)
        {
            throw new PvbException($"records name plugins that are not loaded: {string.Join(", ", absent)}");
        }

        using var arena = new Arena();
        var layout = new CellLayout(arena, forms);
        var laid = cells.Select(c => layout.Cell(c.Data, c.Choice)).ToArray();
        using var files = new AssetFiles(data, loadOrder, arguments.Plugin, installed);
        Console.Error.WriteLine($"building {selection.Interiors.Count} interiors and {selection.Clusters.Count} exterior clusters");
        var today = DateTime.Today;
        var stamp = (ushort)((today.Year - 2000) << 9 | today.Month << 5 | today.Day);
        var previous = arguments.Rebuild ? null : PreviousRun.In(output, arguments.Plugin);
        using var folder = new OutputFolder(output);
        nuint kept = 0;
        Native.Run(arena, arguments.Plugin.FileName, laid, files, folder, arguments.Settings, previous, made =>
        {
            for (nuint i = 0; i < made->CellCount; i++)
            {
                patch.Take(made->Cells + i, forms, stamp);
            }
            foreach (var id in new ReadOnlySpan<uint>(made->Unnamed, checked((int)made->UnnamedCount)))
            {
                Console.Error.WriteLine($"not in the index, which names only cells of Fallout4.esm and {arguments.Plugin}: {forms.Key(id)}");
            }
            folder.Write(PreviousRun.FileOf(arguments.Plugin), new ReadOnlySpan<byte>(made->State, checked((int)made->StateLen)));
            kept = made->KeptCount;
        });
        patch.Write(folder.PathOf(arguments.Plugin.FileName), forms);
        // less the patch and the state
        Console.Error.WriteLine($"{folder.Finish(arguments.Plugin.FileName) - 2} files and {arguments.Plugin} in {output}; {kept} files there are unchanged");
    }
}
