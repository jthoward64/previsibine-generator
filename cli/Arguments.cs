// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Globalization;
using System.Text.Json;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The command line, with the config files it names put in its place.</summary>
public sealed class Arguments
{
    public const string Usage = """
        pvb --data <Data folder> --out <folder> [options]
        pvb --mo2 <ModOrganizer.ini> --profile <name> --out <folder> [options]
          Builds the combined meshes and previs of the load order's cells: files for a Data folder and a patch plugin.

          --plugin <name>          the patch, which also names the shared geometry and index (default Previsibines.esp)
          --plugins <file>         a plugins.txt to take the load order from
          --mo2 <file>             in place of --data and --plugins, the ModOrganizer.ini of an instance of Mod Organizer 2
          --profile <name>         with --mo2, the profile to read; the one last used by default
          --list-profiles          print the profiles of each --mo2
          --config <file>          options from a JSON object, by their names here without the dashes: "set" is an object
                                   of settings, one given more than once an array, one without a value true
          --set <name>=<value>     a setting of the generator; the value is JSON, or a string as it is
          --list-options           print every setting with its default
          --rebuild                build everything, also what an earlier run left in --out that would come out the same
          --loose-copies           write the archived files that loose ones in --data would win over as loose files too, to
                                   be installed over those
          --ps4                    write an archive for the PS4 too, in the folder PS4 of --out; not tested on a console
          --load-order-ids         make the references of mods in XPRI work too, for this load order alone; needs --plugins
                                   or --mo2.                                   Tools such as xEdit show them as others or as errors
          --progress               print how far the build is on the standard output, for pvb-gui
          --dry-run                print the load order and what would be built, and build nothing
          --check                  print the chosen cells whose combined meshes or previs do not work in the load order,
                                   and why, and build nothing

          --view                   print the cells and files of the load order, then each cell asked for on the standard
                                   input, for pvb-gui; build nothing
          --over <folder>          with --view, a folder whose plugins load last and whose files win over those of --data

        What to build, everything that has combined meshes or previs by default; each kind of filter narrows it:
          --only-plugin <name>     cells this plugin has a record of; it is loaded even if --plugins does not enable it
          --only-broken            cells that --check prints, and the clusters they are in
          --new                    also cells that have no combined meshes or previs yet
          --worldspace <id>        exteriors of this worldspace, whether or not they have any
          --cell <id>              this cell, or the cluster it is in; built whether or not it has any
          --cluster <x,y>          the 3 x 3 cluster this cell is in; the same. Needs one --worldspace
          --around                 also the tomes of the clusters next to those built; their combined meshes are kept
          --interiors              no exteriors
          --exteriors              no interiors
          --no-precombine          keep the combined meshes there are and build only previs
          --no-previs              build only combined meshes; the cells are left without previs
          An id is an editor id or a form key such as 05A925:Fallout4.esm. --only-plugin, --worldspace, --cell,
          --cluster and --set can be given more than once.

        """;

    public string? Data { get; private set; }

    /// <summary>One but for <see cref="ListProfiles"/>.</summary>
    public List<string> Mo2 { get; } = [];

    public string? Profile { get; private set; }

    public bool ListProfiles { get; private set; }

    public string? Out { get; private set; }

    public ModKey Plugin { get; private set; } = ModKey.FromFileName("Previsibines.esp");

    public string? PluginsTxt { get; private set; }

    public List<KeyValuePair<string, string>> Settings { get; } = [];

    public HashSet<ModKey> OnlyPlugins { get; } = [];

    public HashSet<string> Worldspaces { get; } = new(StringComparer.OrdinalIgnoreCase);

    public HashSet<string> Cells { get; } = new(StringComparer.OrdinalIgnoreCase);

    public List<(int X, int Y)> Clusters { get; } = [];

    public bool OnlyInteriors { get; private set; }

    public bool OnlyExteriors { get; private set; }

    public bool NoPrecombine { get; private set; }

    public bool NoPrevis { get; private set; }

    public bool ListOptions { get; private set; }

    public bool Rebuild { get; private set; }

    public bool LooseCopies { get; private set; }

    public bool Ps4 { get; private set; }

    public bool LoadOrderIds { get; private set; }

    public bool Progress { get; private set; }

    public bool DryRun { get; private set; }

    public bool Check { get; private set; }

    public bool OnlyBroken { get; private set; }

    public bool New { get; private set; }

    public bool Around { get; private set; }

    public bool View { get; private set; }

    public string? Over { get; private set; }

    public bool Help { get; private set; }

    public static Arguments Parse(IReadOnlyList<string> args)
    {
        var parsed = new Arguments();
        parsed.Take(args);
        if (parsed.OnlyInteriors && (parsed.OnlyExteriors || parsed.Worldspaces.Count > 0 || parsed.Clusters.Count > 0))
        {
            throw new PvbException("--interiors leaves nothing of what --exteriors, --worldspace or --cluster asks for");
        }
        if (parsed.Clusters.Count > 0 && parsed.Worldspaces.Count != 1)
        {
            throw new PvbException("--cluster needs one --worldspace: every worldspace has a cell at a grid position");
        }
        if (parsed is { NoPrecombine: true, NoPrevis: true })
        {
            throw new PvbException("--no-precombine and --no-previs leave nothing to build");
        }
        if (parsed is { Around: true, NoPrecombine: true } or { Around: true, NoPrevis: true })
        {
            throw new PvbException("--around makes tomes that list new combined meshes, so neither --no-precombine nor --no-previs goes with it");
        }
        if (parsed is { Over: not null, View: false })
        {
            throw new PvbException("--over needs --view");
        }
        if (parsed.Mo2.Count > 0 && (parsed.Data ?? parsed.PluginsTxt) is not null)
        {
            throw new PvbException("--mo2 says where the data folder and the plugins.txt are, so neither --data nor --plugins goes with it");
        }
        if (parsed.Mo2.Count > 1 && !parsed.ListProfiles)
        {
            throw new PvbException("--mo2 can be given more than once only with --list-profiles");
        }
        if (parsed.Mo2.Count == 0 && (parsed.ListProfiles || parsed.Profile is not null))
        {
            throw new PvbException("--profile and --list-profiles need --mo2");
        }
        if (parsed is { LoadOrderIds: true, PluginsTxt: null, Mo2.Count: 0 })
        {
            throw new PvbException("--load-order-ids needs --plugins or --mo2: without one the load order need not be the game's");
        }
        if (!parsed.Ps4 && parsed.Settings.Any(s => s.Key.EndsWith(".join.ps4", StringComparison.Ordinal)))
        {
            throw new PvbException("join.ps4 needs --ps4, which sets it and makes the archive for the PS4");
        }
        return parsed;
    }

    private void Take(IReadOnlyList<string> args)
    {
        for (var i = 0; i < args.Count; i++)
        {
            var name = args[i];
            string Value() => i + 1 < args.Count ? args[++i] : throw new PvbException($"{name} needs a value");
            switch (name)
            {
                case "--data":
                    Data = Value();
                    break;
                case "--out":
                    Out = Value();
                    break;
                case "--plugin":
                    Plugin = PluginName(Value());
                    break;
                case "--plugins":
                    PluginsTxt = Value();
                    break;
                case "--mo2":
                    Mo2.Add(Value());
                    break;
                case "--profile":
                    Profile = Value();
                    break;
                case "--list-profiles":
                    ListProfiles = true;
                    break;
                case "--config":
                    Take(ReadConfig(Value()));
                    break;
                case "--set":
                    var setting = Value().Split('=', 2);
                    Settings.Add(setting is [var key, var value] ? KeyValuePair.Create(key, value) : throw new PvbException($"--set {setting[0]}: want name=value"));
                    break;
                case "--only-plugin":
                    OnlyPlugins.Add(PluginName(Value()));
                    break;
                case "--worldspace":
                    Worldspaces.Add(Value());
                    break;
                case "--cell":
                    Cells.Add(Value());
                    break;
                case "--cluster":
                    Clusters.Add(Grid(Value()));
                    break;
                case "--interiors":
                    OnlyInteriors = true;
                    break;
                case "--exteriors":
                    OnlyExteriors = true;
                    break;
                case "--no-precombine":
                    NoPrecombine = true;
                    break;
                case "--no-previs":
                    NoPrevis = true;
                    break;
                case "--list-options":
                    ListOptions = true;
                    break;
                case "--loose-copies":
                    LooseCopies = true;
                    break;
                case "--ps4":
                    Ps4 = true;
                    Settings.AddRange([KeyValuePair.Create("exterior.join.ps4", "true"), KeyValuePair.Create("interior.join.ps4", "true")]);
                    break;
                case "--load-order-ids":
                    LoadOrderIds = true;
                    break;
                case "--rebuild":
                    Rebuild = true;
                    break;
                case "--progress":
                    Progress = true;
                    break;
                case "--dry-run":
                    DryRun = true;
                    break;
                case "--check":
                    Check = true;
                    break;
                case "--only-broken":
                    OnlyBroken = true;
                    break;
                case "--new":
                    New = true;
                    break;
                case "--around":
                    Around = true;
                    break;
                case "--view":
                    View = true;
                    break;
                case "--over":
                    Over = Value();
                    break;
                case "--help" or "-h":
                    Help = true;
                    break;
                default:
                    throw new PvbException($"unknown argument {name}; see --help");
            }
        }
    }

    /// <summary>A config file as the arguments it stands for.</summary>
    private static List<string> ReadConfig(string path)
    {
        var args = new List<string>();
        using var config = JsonDocument.Parse(File.ReadAllText(path), new JsonDocumentOptions { CommentHandling = JsonCommentHandling.Skip, AllowTrailingCommas = true });
        void Add(string name, JsonElement value)
        {
            switch (value.ValueKind)
            {
                case JsonValueKind.True:
                    args.Add($"--{name}");
                    break;
                case JsonValueKind.False:
                    break;
                case JsonValueKind.Array:
                    foreach (var one in value.EnumerateArray())
                    {
                        Add(name, one);
                    }
                    break;
                case JsonValueKind.String:
                    args.AddRange([$"--{name}", value.GetString()!]);
                    break;
                default:
                    throw new PvbException($"{path}: {name}: want a string, a list of them or true");
            }
        }
        if (config.RootElement.ValueKind != JsonValueKind.Object)
        {
            throw new PvbException($"{path}: want a JSON object");
        }
        foreach (var option in config.RootElement.EnumerateObject())
        {
            if (option is { Name: "set", Value.ValueKind: JsonValueKind.Object })
            {
                foreach (var setting in option.Value.EnumerateObject())
                {
                    args.AddRange(["--set", $"{setting.Name}={setting.Value.GetRawText()}"]);
                }
            }
            else if (option.Name == "config")
            {
                throw new PvbException($"{path}: a config file cannot name another");
            }
            else
            {
                Add(option.Name, option.Value);
            }
        }
        return args;
    }

    private static ModKey PluginName(string name) => ModKey.TryFromFileName(name, out var key) ? key : throw new PvbException($"not a plugin name: {name}");

    private static (int X, int Y) Grid(string text) =>
        text.Split(',') is [var x, var y]
        && int.TryParse(x, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var gx)
        && int.TryParse(y, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture, out var gy)
            ? (gx, gy)
            : throw new PvbException($"--cluster {text}: want x,y");
}
