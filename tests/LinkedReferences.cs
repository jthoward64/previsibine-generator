// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// Which linked references keep a static from being combined. Run with `dotnet run tests/LinkedReferences.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Pvb;

const int LargeModel = 0x8000, Marker = 0x80_0000, InitiallyDisabled = 0x800;
var failed = 0;
var mod = new Fallout4Mod(ModKey.FromFileName("Test.esm"), Fallout4Release.Fallout4);
var wall = Base("Wall", 0);
var distant = Base("DistantModel", LargeModel | Marker);
var marker = Base("Marker", Marker);
var keyword = mod.Keywords.AddNew("AnyKeyword");
var multiRefLod = new FormKey(ModKey.FromFileName("Fallout4.esm"), 0x19_5411);
var cell = new Cell(mod) { Flags = Cell.Flag.IsInteriorCell };
mod.Cells.Records.Add(new CellBlock { SubBlocks = { new CellSubBlock { Cells = { cell } } } });
var parent = Place(wall);
var want = new Dictionary<FormKey, (string What, bool Combined)>();

Linked("a static", true, Place(wall));
Linked("a distant model", true, Place(distant));
Linked("a marker", false, Place(marker));
Linked("one with a script", false, Place(wall, r => r.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { new ScriptEntry { Name = "Any" } } }));
Linked("an initially disabled one", false, Place(wall, r => r.MajorRecordFlagsRaw |= InitiallyDisabled));
Linked("a deleted one", false, Place(wall, r => r.IsDeleted = true));
Linked("one with an enable parent", false, Place(wall, r => (r.EnableParent = new EnableParent()).Reference.SetTo(parent.FormKey)));
Linked("one with a link of its own", false, Place(wall, r => r.LinkedReferences.Add(Link(parent.FormKey, FormKey.Null))));
Linked("one that is not there", false, null);
Linked("a static, by a keyword", false, parent, keyword.FormKey);
Linked("a script's, by the keyword of distant models", true, Place(wall, r => r.VirtualMachineAdapter = new VirtualMachineAdapter()), multiRefLod);

var world = new World([mod]);
var read = new CellReader(world).Read(world.Interiors.Values).Single().Refs.ToDictionary(r => r.Key);
foreach (var (key, (what, combined)) in want)
{
    if (read[key].IsCombinable != combined)
    {
        failed = 1;
        Console.WriteLine($"  linked to {what}: want {(combined ? "combined" : "apart")}");
    }
}
Console.WriteLine($"{want.Count} linked references");
return failed;

Static Base(string id, int flags)
{
    var made = mod.Statics.AddNew(id);
    made.Model = new Model { File = $"{id}.nif" };
    made.MajorRecordFlagsRaw = flags;
    return made;
}

PlacedObject Place(Static made, Action<PlacedObject>? with = null)
{
    var placed = new PlacedObject(mod);
    placed.Base.SetTo(made.FormKey);
    with?.Invoke(placed);
    cell.Temporary.Add(placed);
    return placed;
}

void Linked(string what, bool combined, PlacedObject? to, FormKey by = default) =>
    want[Place(wall, r => r.LinkedReferences.Add(Link(to?.FormKey ?? new FormKey(mod.ModKey, 0xFFFFF), by))).FormKey] = (what, combined);

static LinkedReferences Link(FormKey to, FormKey by)
{
    var link = new LinkedReferences();
    link.Reference.SetTo(to);
    link.KeywordOrReference.SetTo(by);
    return link;
}
