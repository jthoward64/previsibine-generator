<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Game side of precombines and previs (from a modder guide)

Source: "Precombine Previs Deep Dive" (a modding guide, last updated Mar 2026, supplied by the project owner, not in
the repo). Everything here is the guide's claim, restated in our words, **unverified** unless a line says
"checked". It is a source of hypotheses for the plugin side, not a spec.

## Terms and files

- A precombine mesh is one `.nif` built from many static references of a cell, stored under `Meshes/Precombined/<master plugin>/`
  and named `<CellFormID>_<HexID>_OC.nif`. A "clean" build moves shared geometry into `<plugin> - Geometry.csg`
  (the mesh carries a hash of that filename) plus a `<plugin>.cdx`; a "filtered" build is bigger (5 to 10 times) and has none.
- A previs file is `vis/<master plugin>/<ID>.uvd`. For an interior the ID is the cell. For an exterior it is the centre cell of
  a 3x3 cluster of cells (centre grid coordinates are multiples of 3). The game works the ID out at runtime
  and does not use the cell's RVIS field.
- The cell fields that tie the files to the plugin: PCMB (when the cell's precombines were built), XCRI (the precombined references
  and meshes), VISI (when previs was built), XPRI (references that are not precombined but are occlusion culled),
  RVIS (cluster centre, informational).

## What a previs file contains (guide's claims)

- Positions of every object inside the cluster's precombine meshes, so previs must be built after the precombines and
  only works with those exact meshes. A mismatch shows as flicker or voids.
- The landscape heightmap of the cluster, so hills occlude objects.
- Occlusion data for the non-precombinable references listed in XPRI (furniture, containers and so on).
  A reference in XPRI that the previs file does not know is never rendered (invisible but still usable).
- Consistent with the tomes: our scene tests show a target per precombined mesh (`0xFD0000NN` ids) and per
  placed reference (FormID ids), which matches.

## Rules the game applies (guide's claims)

- Per cell, state is rebuilt at startup from each plugin's override in load order: a non-partial override replaces PCMB, VISI
  and flags (even when blank), while a blank XCRI or XPRI is ignored. A blank PCMB turns precombines off for the cell, a blank
  VISI or the "No Previs" flag turns previs off, and a precombined reference whose version control stamp is newer than the PCMB
  (or whose land record is) turns precombines off. Turning precombines off on an exterior turns previs off too.
- Previs needs precombines. With precombines on, no reference in XCRI or XPRI is rendered itself. With previs on, the visible parts of the
  meshes, the XPRI references and the landscape are drawn depending on the tome. With previs off everything is drawn.
- Overrides of a precombined reference after the build are ignored (it stays in the mesh), except that a move into another cell
  also draws it there.
- The XPRI and RVIS form ids are not mapped through the load order (game bug), so XPRI only works for references of the base game
  and DLC masters.
- Console `tpc` shows whether previs is active in the cell; `bUseCombinedObjects=0` turns precombines off for the whole game.

## What can be precombined (guide's claims)

Static and static collection references only; not disabled or deleted ones; none with XLRT, XESP, XATR or XEMI fields; no
linked references except for LOD; none with animated, havok-dynamic, billboard, switch, particle or behaviour graph content; not
bases with workshop recipes (in settlements) or a forced location type. XPRI references use these base types: STAT, SCOL, FURN,
CONT, MSTT, ACTI, TACT, FLOR, HAZD, PROJ, TERM. The location ref type `BlockPreVis` excludes a reference from previs, and a base object
"non-occluder" flag excludes it as an occluder.

## CK command line (guide's claims, matches what our oracle does)

- The seed plugin needs a cell override with at least one reference per cell to build. Previs is also built for every cluster adjacent to
  those cells, so a cluster corner cell triggers four clusters.
- `-GeneratePrecombined` writes `CombinedObjects.esp` (only PCMB, XCRI and the version stamp are valid). `-GeneratePreVisData`
  needs those values in the seed first and writes `Previs.esp` (only VISI, RVIS and XPRI are valid).
- Previs generation is memory hungry (tens of GB); removing texture archives helps. "visibility task did not complete" means the
  build hung on a cluster, commonly caused by many references at one point.
- The CK ignores material swaps on base objects and the alpha field of references when precombining (CKPE seed scripts patch around it).

## Consequences for this project

- A previs file for an interior is one tome per cell, and for an exterior one tome per 3x3 cluster, so target counts and
  tile counts in exterior tomes will be large and the cluster edge handling matters.
- The generator must write PCMB, XCRI, VISI and XPRI consistently with the files it writes. The VISI and PCMB stamps and the
  reference version stamps are the checks the game applies at startup.
- Landscape is part of the previs data, so exterior tomes need a landscape representation we have not decoded.

## Alpha test of lighting materials

From a study of the runtime of Fallout4.exe 1.11.240.0 and its shaders. Not tested in game beyond one view: the panes of
`DecoMainA1x1Win07Full01.nif` drawn by this rule have the holes the game shows.

- With the BGSM's alpha test on (byte 42), a pixel is a hole when texture alpha times vertex alpha is below
  `(reference + 1) / 255`, or below 6/255 when the reference (byte 41) is 4. Equal is solid. Vertex alpha is 1 for a mesh without
  vertex colours.
- The material's reference replaces that of the nif's NiAlphaProperty.
- Materials animated as trees leave vertex alpha out.
- Two shapes with the same texture and reference can so differ: `WindowSheetDeco02NoDecal` has panes with texture alpha 82 and
  vertex alpha 25, which makes 8 of 255 against a cutoff of 11. The decal version has vertex alpha 229 and is solid.

## Materials as JSON text (to test in game)

Some mods ship BGSM and BGEM files holding JSON text instead of the binary format. Whether the game draws world objects
that use them is not known:

- Collective Modding Toolkit's material checker reports, as tested in game, that the mesh is invisible or the game crashes.
- The base game ships five (`Materials\Interface\*.BGEM`, for the HUD and menus) and `Fallout4.exe` holds the key names.

Until it is tested they never occlude, which is safe either way but loses culling behind them.

TODO: look at world objects with such materials in game. Vault 1080 Patched and Optimized has 16, among them
`concrete01.bgsm` and `churchstonewall03.bgsm`; first find which placed objects use them. If they are drawn, read the same
fields from JSON as from the binary format (`bAlphaTest`, `eAlphaBlendMode`, `sDiffuseTexture` and so on).

## Reference placement (measured)

A placed reference with position `p`, stored rotation `(rx, ry, rz)` in radians and scale `s` puts a model point `v` at
`p + s * Rx(-rx) * Ry(-ry) * Rz(-rz) * v`, with `Ra(t)` the right-handed rotation by `t` about axis `a` applied to column
vectors. So a positive `rz` turns the object clockwise seen from above, the same sense as the game's heading.

Measured against the CK's own placements: the instances in the packed combined geometry of the vanilla precombined meshes of
QuincyPD01 and nine Commonwealth cells (-19..-17, 14..16) were matched to references by position (2,064 instances,
1,584 matched). Every matched instance of a tilted (rx or ry non-zero) non-SCOL reference has this rotation matrix to
within 7e-7. The only misfits (two references, error up to 1.85) are SCOL references, whose instances are the SCOL's parts:
an instance at the reference's origin still carries its part's own rotation. Rotations about Z alone also reproduce
the tome's 0x44 boxes of references that are their own targets (a hooded lamp to 0.01 units).
