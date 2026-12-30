// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// What a workbench can scrap. Run with `dotnet run tests/Workshops.cs`.
#:project ../cli/pvb.csproj
#:property AllowUnsafeBlocks=true
#:property InvariantGlobalization=true

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Pvb;

const int InitiallyDisabled = 0x800;
var failed = 0;
var mod = new Fallout4Mod(ModKey.FromFileName("Test.esm"), Fallout4Release.Fallout4);

var isWorkshop = Named("Workshop", mod.Keywords.AddNew());
var hasArea = Named("WorkshopLinkedPrimitiveKeyword", mod.Keywords.AddNew());
var bench = mod.Containers.AddNew();
bench.Keywords = [isWorkshop.ToLink<IKeywordGetter>()];
var marker = mod.Activators.AddNew();
var (crate, listed, rock) = (mod.Statics.AddNew(), mod.Statics.AddNew(), mod.Statics.AddNew());
var list = mod.FormLists.AddNew();
list.Items.Add(listed.ToLink());
mod.ConstructibleObjects.AddNew().CreatedObject.SetTo(crate);
mod.ConstructibleObjects.AddNew().CreatedObject.SetTo(list);
var workshops = new Workshops(new World([mod]));

var open = Placed(marker, new(0, 0, 0), 0);
open.Primitive = Box(200);
var shut = Placed(marker, new(1000, 0, 0), InitiallyDisabled);
shut.Primitive = Box(200);
var withAreas = Placed(bench, new(5000, 0, 0), 0);
foreach (var area in new[] { open, shut })
{
    area.LinkedReferences.Add(new LinkedReferences { KeywordOrReference = hasArea.ToLink<IKeywordLinkedReferenceGetter>(), Reference = withAreas.ToLink<IPlacedGetter>() });
}

var benches = workshops.Among([open, shut, withAreas]);
Same("in an area", true, benches.CanScrap(crate.FormKey, new(50, 0, 0)));
Same("of a list", true, benches.CanScrap(listed.FormKey, new(50, 0, 0)));
Same("that nothing makes", false, benches.CanScrap(rock.FormKey, new(50, 0, 0)));
Same("in an area that a game can open", true, benches.CanScrap(crate.FormKey, new(1050, 0, 0)));
Same("between the areas", false, benches.CanScrap(crate.FormKey, new(500, 0, 0)));
Same("at a bench whose areas are elsewhere", false, benches.CanScrap(crate.FormKey, new(5000, 0, 0)));

benches = workshops.Among([Placed(bench, new(0, 0, 0), 0)]);
Same("near a bench without areas", true, benches.CanScrap(crate.FormKey, new(4900, 0, 0)));
Same("far from it", false, benches.CanScrap(crate.FormKey, new(5100, 0, 0)));
return failed;

Keyword Named(string use, Keyword keyword)
{
    mod.DefaultObjects.Add(new DefaultObject(mod) { EditorID = use, Object = keyword.ToLink<IFallout4MajorRecordGetter>().AsNullable() });
    return keyword;
}

PlacedObject Placed(IFallout4MajorRecordGetter of, P3Float at, int flags)
{
    var placed = new PlacedObject(mod) { Position = at, MajorRecordFlagsRaw = flags };
    placed.Base.SetTo(of.FormKey);
    return placed;
}

PlacedPrimitive Box(float side) => new() { Bounds = new(side, side, side), Type = PlacedPrimitive.TypeEnum.Box };

void Same<T>(string what, T want, T got)
{
    if (!EqualityComparer<T>.Default.Equals(want, got))
    {
        failed = 1;
        Console.WriteLine($"{what}: want {want}, got {got}");
    }
}
