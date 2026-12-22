<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Visibility precomputation since Umbra 3: what could help the generator

A literature search of 2026-12-22 for techniques that could improve an offline generator when the runtime and file
format are fixed. Sources marked (abstract) were not opened in full; treat their claims as unverified until read.

## Most likely to help

1. **Cost-model merging with a merge history tree.** Mattausch, Bittner, Wimmer 2006, "Adaptive Visibility-Driven View
   Cell Construction", EGSR (read in full). Cost is the sum over cells of the chance the camera is in the cell times
   the render time of what it lists. Top-down splits, then greedy bottom-up merging of the neighbour pair that raises
   cost least, recorded in a tree that can be cut at any cell or memory budget. 20 to 30% lower render cost than the
   best kd baseline. One merge run yields every size and quality point, so the trade is measured, not guessed.
   The follow-up, Mattausch, Bittner, Wonka, Wimmer 2007, "Optimized Subdivisions for Preprocessed Visibility",
   Graphics Interface (read in full), ranks the next step by render-cost drop divided by memory increase: 16 to 153%
   speedup at equal memory. The same ratio ranks merges under a size budget.
2. **Guided sampling with a discovery-rate stop.** Koch, Wimmer 2021, "Guided Visibility Sampling++", PACMCGIT 4(1)
   (read in full). Random rays seed a queue; border sampling flood-fills round each hit triangle and reverse sampling
   probes depth discontinuities, batched on GPU ray tracing. A view cell converges in 0.1 to 2 s on 2 to 13 M
   triangles; pixel error 0.09 to 5.4 against 20 to 235 for random rays in the same time. Sampling stops when a round
   finds fewer than 10 or 50 new triangles; 99.5% of the set comes from the first round. For us: rays aimed by what
   was found, and a defensible rule for when a cell has enough samples.
3. **One ray population for all cells.** Bittner, Mattausch, Wonka, Havran, Wimmer 2009, "Adaptive Global Visibility
   Sampling", ACM TOG 28(3) (abstract). Each ray credits every cell it crosses, with ray mutation; over ten times
   faster than sampling per cell. Our GPU check already walks every sample ray through the cells.

## Other findings

- **No statistical guarantee exists** in what was found for missed objects: the literature measures pixel error and
  stops on discovery rate.
- **Portal placement.** Haumont, Debeir, Sillion 2003, "Volumetric cell-and-portal generation", CGF 22(3) (abstract):
  a watershed on a distance field puts portals at constrictions. Reported elsewhere to over-segment in 3D. Possible
  use: bias cuts toward distance-field minima so portals land on doorways.
- **Leak-proof voxels.** Schwarz, Seidel 2010, TOG 29(6); Laine 2013, EGSR (abstract): conservative and
  6-separating GPU voxelisation with provable separability, a guarantee that no sub-voxel hole opens a portal.
- **Alternatives to greedy merging.** No paper found applying spectral, min-cut or annealing methods to visibility
  cells. Nearest: van de Panne, Stewart 1999, EGSR (abstract), clustering by similarity of visible sets.
- **Online or learned sets.** Voglreiter et al. 2023, "Trim Regions", TOG 42(4); Wang et al. 2025, "NeuralPVS",
  SIGGRAPH Asia (abstract). NeuralPVS reports under 1% missed geometry at about 100 Hz. Relevant to a runtime
  replacement, not to a baker.
- **Engine practice.** Umbra 3 (Game Developer article): merge across the lowest-occlusion portal to a threshold or
  memory budget, in levels; tens to hundreds of cells a tile. Unity's defaults (search summary): smallest hole 25 cm,
  smallest occluder 5 m. Witcher 3, GDC 2014: 250 to 300 MB for an 8 km world, about 1.8 ms a query. Unreal's
  precomputed visibility: cells only above walkable surfaces, 220 units of play height.
