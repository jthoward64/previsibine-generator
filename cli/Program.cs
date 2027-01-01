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
        if (arguments.ListProfiles)
        {
            ListProfiles(arguments.Mo2);
            return 0;
        }
        if (!arguments.View)
        {
            Native.Check(arguments.Settings);
        }
        var install = arguments.Mo2 is [var mo2] ? new Mo2(mo2).Install(arguments.Profile, arguments.Over)
            : arguments.Data is { } data ? new Install(data, [data], arguments.PluginsTxt, arguments.Over)
            : throw new PvbException("--data is missing; see --help");
        if (arguments.View)
        {
            View(install);
            return 0;
        }
        using var arena = new Arena();
        if (Prepare(arena, install, arguments) is { } job)
        {
            // the load order is most of what is in memory by now
            GC.Collect(2, GCCollectionMode.Aggressive, blocking: true, compacting: true);
            Build(arena, job, install, arguments);
        }
        return 0;
    }

    /// <summary>A line for each profile, or for why an instance cannot be read.</summary>
    private static void ListProfiles(IEnumerable<string> instances)
    {
        foreach (var ini in instances)
        {
            try
            {
                foreach (var profile in new Mo2(ini).Profiles)
                {
                    Console.WriteLine($"profile\t{ini}\t{profile}");
                }
            }
            catch (Exception e) when (e is PvbException or IOException or UnauthorizedAccessException)
            {
                Console.WriteLine($"error\t{ini}\t{e.Message.ReplaceLineEndings(" ")}");
            }
        }
    }

    private static void View(Install install)
    {
        var (mods, installed, all) = LoadOrder.Open(install, null);
        try
        {
            using var files = new AssetFiles(install, [.. mods.Select(m => m.ModKey)], installed);
            using var to = new StreamWriter(Console.OpenStandardOutput(), bufferSize: 1 << 16);
            new View(new World(mods), install, files.Archives, all, to).Run(Console.In);
        }
        finally
        {
            mods.ForEach(m => m.Dispose());
        }
    }

    /// <summary>What <see cref="Build"/> needs, with nothing of the load order it was read from.</summary>
    private sealed record Job(IReadOnlyList<Part> Parts, IReadOnlyList<ModKey> LoadOrder, Installed Installed, Selection.Counts Counts);

    private sealed record Part(ModKey Plugin, PvbCell[] Cells, Patch Patch, Forms Forms);

    /// <summary>Null when there is nothing to build but only to print. A method of its own so that what it reads can be freed after it.</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static Job? Prepare(Arena arena, Install install, Arguments arguments)
    {
        var (mods, installed, _) = LoadOrder.Open(install, arguments.Plugin, arguments.OnlyPlugins);
        try
        {
            var world = new World(mods);
            var faults = arguments.Check || arguments.OnlyBroken ? FaultsOf(world, install, installed) : null;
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
            return new Job(LayOut(arena, world, selection, arguments, new Regions(world, install.Plugins)), mods.Select(m => m.ModKey).ToList(), installed, selection.Count());
        }
        finally
        {
            mods.ForEach(m => m.Dispose());
        }
    }

    private static Dictionary<FormKey, List<Fault>> FaultsOf(World world, Install install, Installed installed)
    {
        using var files = new AssetFiles(install, [.. world.Mods.Select(m => m.ModKey)], installed);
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

    /// <summary>The cells as the library takes them, in as many patches as they need.</summary>
    private static List<Part> LayOut(Arena arena, World world, Selection selection, Arguments arguments, Regions regions)
    {
        var chosen = selection.Cells().ToList();
        Console.Error.WriteLine($"reading {chosen.Count} cells, {chosen.Count(c => c.Built)} to build");
        var cells = new CellReader(world).Read(chosen.Select(c => c.Cell)).ToDictionary(c => c.Cell.Key);
        var places = arguments.LoadOrderIds ? new Places(world) : null;
        var stamp = Dates.Of(DateTime.Today);
        var copies = Patch.Copy(world, chosen.Where(c => c.Built), stamp, places is null).ToDictionary(c => c.Of.Key);
        var worldspaces = selection.Clusters.Select(c => c.World).Distinct().ToDictionary(w => w, w => Patch.Named(Patch.Copy(w)).ToHashSet());
        foreach (var kept in copies.Values.SelectMany(c => c.Kept).GroupBy(k => (k.Of, k.LostTo)))
        {
            Console.Error.WriteLine($"kept {kept.Count()} cell edits of {kept.Key.Of} that {kept.Key.LostTo} loses: {string.Join(", ", kept.Select(k => k.Field).Distinct())}");
        }
        Unit UnitOf(CellVersions? interior, (WorldspaceVersions World, (int X, int Y) Centre) cluster)
        {
            var own = (interior is not null ? [selection.Choose(interior)] : selection.Cells(cluster.World, cluster.Centre)).ToList();
            var plugins = own.SelectMany(c => cells[c.Cell.Key].Named(c.Precombine).Select(k => k.ModKey).Concat(c.Built ? copies[c.Cell.Key].Plugins.Concat(c.Cell.Worldspace is { } w ? worldspaces[w] : []) : [])).ToHashSet();
            return new Unit(interior, cluster, plugins, own.Where(c => c.Precombine).Sum(c => cells[c.Cell.Key].Refs.Count(r => r.IsCombinable)));
        }
        var units = selection.Interiors.Select(i => (Interior: (CellVersions?)i, Cluster: default((WorldspaceVersions, (int, int)))))
            .Concat(selection.Clusters.Select(c => (Interior: (CellVersions?)null, Cluster: c))).AsParallel().AsOrdered().Select(u => UnitOf(u.Interior, u.Cluster)).ToList();
        var loaded = world.Mods.Select(m => m.ModKey).ToList();
        if (units.SelectMany(u => u.Plugins).Distinct().Except(loaded).ToList() is { Count: > 0 } absent)
        {
            throw new PvbException($"records name plugins that are not loaded: {string.Join(", ", absent)}");
        }
        var groups = Parts.Of(units);
        return groups.Select((group, i) =>
        {
            var given = selection.Cells(group.Select(u => u.Interior).OfType<CellVersions>(), group.Where(u => u.Interior is null).Select(u => u.Cluster)).ToList();
            var named = group.SelectMany(u => u.Plugins).ToHashSet();
            // the game compares XPRI by place, and with all of these a master of the game has the same in the patch
            var forms = new Forms(loaded.Where(m => named.Contains(m) || LoadOrder.Fixed.Contains(m)).ToList());
            var layout = new CellLayout(arena, forms, regions);
            var patch = new Patch(Parts.Name(arguments.Plugin, i + 1), Parts.Note(arguments.Plugin, i + 1), given.Where(c => c.Built).Select(c => copies[c.Cell.Key]), stamp, places);
            return new Part(Parts.Name(arguments.Plugin, i + 1), given.Select(c => layout.Cell(cells[c.Cell.Key], c)).ToArray(), patch, forms);
        }).ToList();
    }

    private static unsafe void Build(Arena arena, Job job, Install install, Arguments arguments)
    {
        var (output, parts) = (arguments.Out!, job.Parts);
        Directory.CreateDirectory(output);
        var there = Parts.In(new Install(output, [output], null).Plugins, arguments.Plugin);
        foreach (var part in parts.Skip(1).Select(p => p.Plugin).Where(p => File.Exists(Path.Combine(output, p.FileName)) && !there.ContainsValue(p) || job.LoadOrder.Contains(p)))
        {
            throw new PvbException($"the build needs {parts.Count} patches, and there is a {part} that is not part of {arguments.Plugin}: choose another --plugin");
        }
        using var files = new AssetFiles(install, job.LoadOrder, job.Installed);
        Console.Error.WriteLine($"building {job.Counts.Interiors} interiors and {job.Counts.Clusters} exterior clusters{(parts.Count > 1 ? $" in {parts.Count} patches" : "")}");
        var progress = arguments.Progress ? new Progress(Console.Out, job.Counts.Combined, job.Counts.Tomes) : null;
        var folders = new List<OutputFolder>();
        var done = false;
        try
        {
            foreach (var part in parts)
            {
                folders.Add(new OutputFolder(output, part.Plugin, arguments.Rebuild, arguments.Ps4) { Done = progress is null ? null : progress.Done });
            }
            if (folders.Any(f => f.HasProgress))
            {
                Console.Error.WriteLine("going on from a build that did not end");
            }
            var orders = parts.Zip(folders, (part, folder) =>
            {
                var known = Path.Combine(output, OutputFolder.StateOf(part.Plugin));
                return new Native.Order(part.Plugin.FileName, part.Cells, folder, !arguments.Rebuild && File.Exists(known) ? File.ReadAllBytes(known) : []);
            }).ToList();
            var kept = new List<string>[parts.Count];
            var absent = new Dictionary<string, int>();
            Native.Run(arena, orders, files, arguments.Settings, (n, made) =>
            {
                for (nuint i = 0; i < made->CellCount; i++)
                {
                    parts[n].Patch.Take(made->Cells + i, parts[n].Forms);
                    foreach (var apart in new ReadOnlySpan<PvbApart>(made->Cells[i].Apart, checked((int)made->Cells[i].ApartCount)))
                    {
                        if (apart.Why.ToString() is var why && why.EndsWith(": not found"))
                        {
                            absent[why] = absent.GetValueOrDefault(why) + 1;
                        }
                    }
                }
                folders[n].Write(OutputFolder.StateOf(parts[n].Plugin), new ReadOnlySpan<byte>(made->State, checked((int)made->StateLen)));
                kept[n] = new ReadOnlySpan<PvbStr>(made->Kept, checked((int)made->KeptCount)).ToArray().Select(k => k.ToString()).ToList();
            });
            if (absent.Count > 0)
            {
                var named = absent.OrderByDescending(a => a.Value).ThenBy(a => a.Key).Select(a => $"{a.Value} {a.Key}").ToList();
                Console.Error.WriteLine($"{absent.Values.Sum()} references are not combined, as files of their models are missing:{(named.Count > 3 ? "\n  " : " ")}{string.Join(named.Count > 3 ? "\n  " : ", ", named)}");
            }
            foreach (var (part, folder) in parts.Zip(folders))
            {
                part.Patch.Write(folder.ToWrite(part.Plugin.FileName), part.Forms);
            }
            // all of them first, so that one that cannot be placed leaves the others as they were
            for (var n = 0; n < parts.Count; n++)
            {
                folders[n].Stage(kept[n]);
            }
            for (var n = 0; n < parts.Count; n++)
            {
                // less the patch and the state
                Console.Error.WriteLine($"{folders[n].Place(parts[n].Plugin.FileName) - 2} files and {parts[n].Plugin} in {output}; {kept[n].Count} files made before are kept");
                if (folders[n].LackingPs4 is > 0 and var lacking)
                {
                    Console.Error.WriteLine($"{lacking} combined meshes of {parts[n].Plugin} are of a build without --ps4 and not in {OutputFolder.Ps4ArchiveOf(parts[n].Plugin)}: build all of it with --ps4");
                }
                if (folders[n].RemovedPs4)
                {
                    Console.Error.WriteLine($"{OutputFolder.Ps4ArchiveOf(parts[n].Plugin)} of an earlier build is removed, as it no longer fits: --ps4 builds it again");
                }
            }
            done = true;
        }
        finally
        {
            var unfinished = !done && folders.Any(f => f.HasProgress);
            folders.ForEach(f => f.Dispose());
            if (unfinished)
            {
                Console.Error.WriteLine("what is finished is kept: the same build again goes on from it");
            }
            // else another run may have it open
            else if (folders.Count == parts.Count)
            {
                OutputFolder.Clear(output, arguments.Plugin);
            }
        }
        foreach (var part in there.Where(p => p.Key > parts.Count).Select(p => p.Value))
        {
            OutputFolder.Retire(output, part);
            Console.Error.WriteLine($"{part} of an earlier build is removed: this one needs no more than {parts.Count}. Remove it where it is installed too");
        }
        var copies = CopyLoose(parts.Select(p => p.Plugin), files, output, install, arguments);
        foreach (var loose in new[] { Path.Combine("meshes", "precombined"), "vis" }.Select(f => Path.Combine(output, f)).Where(Directory.Exists)
            .Where(f => Directory.EnumerateFiles(f, "*", SearchOption.AllDirectories).Any(l => !copies.Contains(Path.GetRelativePath(output, l)))))
        {
            Console.Error.WriteLine($"{loose}: the game takes loose files over those in the archive; delete those of an earlier build");
        }
    }

    /// <summary>Copies the archived files that loose ones win over, or says that there are some. Returns the paths of the copies.</summary>
    private static HashSet<string> CopyLoose(IEnumerable<ModKey> patches, AssetFiles files, string output, Install install, Arguments arguments)
    {
        var archives = patches.Select(p => Path.Combine(output, OutputFolder.ArchiveOf(p))).Where(File.Exists).Select(p => new Ba2(p)).ToList();
        try
        {
            var beaten = archives.SelectMany(a => a.Files.Select(f => (Path: files.LoosePrevis(f.Path), Read: (Func<Lent>)(() => a.Read(f))))).Where(f => f.Path is not null).Select(f => (f.Path!, f.Read)).ToList();
            var copies = new LooseCopies(output, arguments.Plugin);
            var taken = copies.Replace(arguments.LooseCopies ? beaten : []);
            if (copies.Paths.Count > 0)
            {
                Console.Error.WriteLine($"{copies.Paths.Count} files of the archive are loose too, as {install.Name} has loose ones of their names: install them over those");
            }
            else if (beaten.Count > 0 && !arguments.LooseCopies)
            {
                Console.Error.WriteLine($"{beaten.Count} files of the archive have loose ones of their names in {install.Name}, which the game takes instead; see --loose-copies");
            }
            if (taken.Count > 0)
            {
                Console.Error.WriteLine($"{taken.Count} loose files in {output} are not of this program and stay, and the game takes them over those in the archive: {taken[0]}{(taken.Count > 1 ? " and others" : "")}");
            }
            return copies.Paths;
        }
        finally
        {
            archives.ForEach(a => a.Dispose());
        }
    }
}
