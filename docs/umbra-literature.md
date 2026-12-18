<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Umbra literature synthesis

Scope: public sources only, from /home/jthoward/Downloads/Umbra. No game binaries consulted.
Labels: STATED = the source says it. INFERRED = my reading, may be wrong.

## Source key

| Key | File | What it is |
|---|---|---|
| P431 | U.S. Patent 8,988,431 page (Justia), Umbra Software, filed Aug 2012, granted 2015 | Conservative cell and portal graph generation |
| A331 | Application 20140043331 page | Same spec as P431 (published application) |
| P924 | U.S. Patent 9,342,924 page, divisional of P431 | Same spec, different claims |
| A791 | Application 20150154791 page | Published application of P924 |
| P177 | U.S. Patent 9,691,177 page | Occluder simplification using planar sections |
| HOW | "How Unity Occlusion Culling (Umbra 3) Works.html" | Umbra3D article (originally on Medium), reposted |
| U43 | "Occlusion culling in Unity 4.3_ The basics.html" | Unity blog post by an Umbra engineer, Dec 2013 |
| AILA | Aila2004.pdf | Aila and Miettinen, dPVS, IEEE CG&A 2004 |
| TELLER | siggraph91.pdf | Teller and Sequin, Visibility Preprocessing for Interactive Walkthroughs, SIGGRAPH 1991 |
| TRIM | 3592434.pdf | Voglreiter et al., Trim Regions, ACM TOG 42(4) 2023 |

Notes on the set:
- P431, A331, P924 and A791 share one description. I diffed them: differences are claim sets, a divisional
  cross reference, and typos (P924/A791 write "A-B" in one place where "A+B" is meant). Citations below say
  "patent spec" for the shared text and give the claim set when it matters.
- The patent spec is 2D-centred in its figures but says the method applies to 3D, and gives 3D specifics
  (octree voxelisation, view tree) in the text.
- HOW is by the same company as the patents and covers the same pipeline in prose, with a few extra facts.
- AILA (dPVS) is the predecessor system (Hybrid Graphics, later Umbra). It is a runtime dynamic system, not a
  baked-tome system. It contributes little to the file format.
- TRIM does not mention the Umbra middleware (the word "umbra" there means the shadow region). It is general
  from-region PVS background only. The supplemental folder (TrimRegionData.pdf, xlsx, mp4) has nothing
  relevant to Umbra; I did not read it further.
- Nothing in any source gives a byte layout, bit width, or on-disk format of a tome. All format content below
  is inference.
- The terms "collapsed leaf tiles", "LOD tiles", "connecting LOD tiles", "gates" and "clusters" do NOT appear
  in any of these sources (I searched). Section 4 and the glossary say what the sources do support instead.

---

## 1. Cell and portal graph generation from geometry

### 1.1 Pipeline overview

- STATED (patent spec, Fig. 4, claim 1 of P431): input geometry is voxelised, voxels are tagged solid or
  empty, an initial cell and portal graph is built, then the graph is simplified by repeatedly growing a cell
  by merging neighbours until a measure of occlusion would be exceeded.
- STATED (HOW "Occlusion data generation"): high level is a raw, evenly distributed initial portal graph,
  progressively simplified by removing data that contributes little occlusion. Input meshes are used only in
  the initial phase to decide whether a voxel (or axis-aligned box) is solid or empty.
- STATED (HOW): this makes the algorithm independent of geometric complexity, because the result only has to
  approximate the geometry conservatively.
- STATED (U43): bake = voxelise scene, group voxels into cells, connect cells with portals. That data plus
  "a few other important bits" is what Unity calls occlusion data.

### 1.2 Voxelisation

- STATED (patent spec, Fig. 4 step 402): voxels are squares (2D) or cubes (3D) tagged solid if they intersect
  geometry, empty otherwise.
- STATED (patent spec, 3D passage near Fig. 7): in 3D an octree is split until the node is smaller than the
  smallest hole, or until no solid triangle intersects the node. A leaf holding a triangle is a solid voxel,
  otherwise an empty voxel.
- STATED (patent spec; U43): the "smallest hole" parameter is the voxel size. U43: it "maps almost directly to
  the voxel size". Patent: smaller voxels reduce error at the cost of preprocessing time.
- STATED (HOW "Initial cell generation"): a hole in the mesh smaller than the voxel size is not captured by a
  path of empty voxels and does not create connectivity. This is the one place conservativeness is not
  guaranteed by construction, and the article says such holes are rare and often unintended.
- STATED (HOW): static target objects (occludees) are voxelised the same way and assigned to cells; if the
  same geometry is both occluder and target, half the work is saved.
- STATED (U43, "Backface threshold"): not every object is an occluder; only occluders contribute to the
  backface test, occludees do not.
- INFERRED: in the user's data, geometry "thickened by the smallest-hole size 16" matches the statement that
  smallest hole is the voxel size and that conservative voxelisation errs toward solid. A 16-unit voxel with a
  128-unit cell edge gives 8 voxels per cell edge, which is consistent with the patent saying the initial cell
  size is "a number of voxels" determined by the smallest hole.

### 1.3 Initial cells (flood fill) and what a cell is

- STATED (HOW): subdivide the scene into an axis-aligned grid of nodes (cubes). The grid node size is chosen
  to match the granularity at which occlusion features are sampled. Flood-fill empty voxels inside each node
  into non-connected regions. Each region is an initial candidate cell. Cells of a cube are therefore the
  connected empty regions of that cube.
- STATED (patent spec): the "initial cell size" parameter sets the side length of a cell, in voxels. Cells
  can be smaller than that where solid geometry splits a cell. In 3D, for each octree subtree of size
  "cell size parameter", all empty voxels are flood-filled using octree neighbour finding.
- STATED (patent spec): cell metadata includes the AABB of the cell's empty voxels (an OBB is mentioned as an
  alternative). Static objects intersecting empty voxels are added to that cell's metadata; objects touching
  solid voxels are added to the cells of neighbouring empty voxels.
- STATED (patent spec, runtime part): final cells "are no longer easily captured by simple geometric shapes"
  after merging, which is why a separate view tree is needed to locate the camera.
- INFERRED: before merging, a cell is a connected empty region of one grid cube and its AABB is the bound of
  those voxels. A tome that stores cells as axis-aligned boxes, edges on multiples of the cube size, fits an
  unmerged or lightly merged graph. The cell-size parameter (smallest occluder in Unity terms, see 1.8) would
  then be the grid pitch (128 in the user's data).

### 1.4 Portals

- STATED (HOW): for each empty voxel group, intersect it with the cube faces and store the axis-aligned
  bounds of that intersection as a portal rectangle. A portal is matched to the neighbouring portal generated
  on the other side of the cube face.
- STATED (patent spec): for an empty voxel, visit empty neighbours; if a neighbour belongs to a different
  cell, add a portal between them. The portal shape is the intersection of voxel bounding boxes. Testing
  neighbour voxels in different cells is also the claim 2 wording of P431.
- STATED (patent spec, Fig. 7 discussion): no portal exists where a cell borders solid voxels. Portals are on
  the shared perimeter between cells only.
- STATED (patent spec): a portal is an edge of the graph, a cell is a node. Visibility between nodes is
  evaluated by checking whether a path exists in the graph.
- INFERRED: portals are axis-aligned rectangles lying on a cube face and carried twice (once per side). That
  matches "16-byte face records give each cell's neighbour and the shared face rectangle", with the
  rectangle on a grid-aligned plane needing only two extents plus a plane id.

### 1.5 Simplification: merging cells

- STATED (patent spec, Fig. 5, claims): a cell group grows by trying neighbouring cells in each direction,
  one row at a time. Portals between the group and the candidate, and portals coincident in the candidate,
  are ignored for the test. Random points on the group's outgoing portals and on the candidate's outgoing
  portals are paired; rays are cast between them through the initial graph; a ray is occluded if the two
  points cannot see each other. The occlusion value is the area of outgoing portals times the ratio of
  occluded rays. If it is under the user threshold, the candidate is merged and interior portals are removed.
  The group is finalised when no direction can grow. Then a new ungrouped empty cell starts a new group.
- STATED (patent spec): the threshold is defined by the total area of outgoing portals and the "feature
  size" parameter. Feature size is the size of occluding features to ignore (the patent example is 10 feet:
  occluders smaller than that are removed by simplification).
- STATED (HOW "Graph simplification"): alternative description. Find the portal with the smallest occlusion
  value, remove it by merging the two cells it connects, and iterate up to a threshold score or a fixed
  memory budget. Local heuristics are used because global optimal analysis is too expensive. Simplification
  can be hierarchical: at each new level, connect the external portals of neighbouring volumes and simplify
  the combined graph with a decreasing threshold.
- STATED (patent spec): determinism. Portal generation is deterministic.
- INFERRED: two different merge descriptions (greedy group growing by ray test in the patent; smallest-portal
  removal in HOW). A real tome may be the output of either, or a variant. Under the first, merged cells are
  unions of grid cells with no simple shape, so the file would need some other representation for them (see
  view tree, 3.2). Under the second, same.

### 1.6 What "conservative" means

- STATED (patent spec; HOW; U43): the system may report an object visible when it is not (false positive,
  wasted drawing) but must never report a visible object as hidden (false negative). Simplification and
  voxel errors must be on the "visible" side.
- STATED (HOW): this is judged against the reference of drawing everything in the frustum.
- STATED (U43): queries "never return false negatives". Camera locations stripped by the backface test give
  undefined results; on error all objects are just frustum culled.
- STATED (patent spec, runtime): conservative rasterisation of portals into a 1-bit coverage buffer handles
  geometry edges conservatively.

### 1.7 Dynamic and tiled generation

- STATED (patent spec; HOW "Tiles"): the world is split into spatial computation units called tiles, computed
  independently and in parallel or distributed. Only the tiles being processed need high-resolution voxel
  memory (unsimplified voxelisation can take gigabytes). Because generation is deterministic, per-tile results
  can be cached by hashed input, so only changed parts are recomputed, and results can be shared over a
  network. At runtime visibility data can be streamed per tile.

### 1.8 Parameters (all sources)

| Parameter | Source | Role | Values stated |
|---|---|---|---|
| smallest hole | patent spec, U43, claim 4 of P431 | voxel size. Input resolution. Holes smaller than this are sealed. | Unity default 25 cm; "5 cm to 50 cm" works for human-scale games (U43) |
| smallest occluder | U43 | output resolution. Maps "directly to how large cells Umbra creates". Larger: faster runtime, more false positives, smaller data. | Unity default 5 m; 2 to 6 m suggested (U43) |
| initial cell size | patent spec | cell side length, as a count of voxels derived from smallest hole. Affects generation runtime and memory | none |
| feature size | patent spec | size of occluding features the simplification may discard; scales merge threshold | example 10 feet |
| backface threshold | U43 | percent. Cells from which more than this share of visible occluder geometry is back-facing are dropped. Size optimisation only | 100 = disabled (Unity default); 90 suggested to try; 70 used as an example |
| occlusion threshold | patent spec | max allowed (portal area x occluded ray ratio) for a merge | none |
| camera collision radius | patent spec, HOW | how far collapsing may go in the view tree (3.2) | none |
| rasterisation / runtime resolution | HOW | coverage buffer and depth buffer sizes, scalable by platform | 128x128 16-bit depth, 85 KB work memory (HOW) |

- STATED (U43): smallest hole and smallest occluder are described as the input and output resolutions.
- INFERRED: the user's decoded 128 / 16 pair corresponds to smallest occluder / smallest hole in engine units.
  Ratio 8, versus Unity defaults of 5 m / 25 cm = 20. The ratio is a parameter choice, not a format constant.
- INFERRED: backface-dropped cells would be absent from the tome. A decoder should expect regions of space
  (under terrain, inside walls) with no cell, and a point-location result of "no cell".
- STATED (U43): the backface test works by random-sampling rays from each cell and counting back-face hits.

---

## 2. How visibility is computed and stored

### 2.1 What the Umbra sources store

- STATED (HOW "Run-time portal culling"): the stored model is a portal graph, not per-cell lists of visible
  things. Visibility is not precomputed cell to cell. It is resolved at runtime by rasterising portals through
  the graph. HOW contrasts this explicitly with PVS, where visibility relations between view cells and
  entities are stored per cell.
- STATED (HOW): static objects are assigned to cells at bake time (via the voxel representation). Dynamic
  objects are handled at runtime against the depth buffer built by the traversal.
- STATED (patent spec): cell metadata holds a reference list of objects associated with that cell (AABB,
  object references).
- STATED (HOW; patent spec): LOD versions of the occlusion data can be produced by hierarchical
  simplification, and the runtime picks the level by distance from the viewpoint.
- No source states any bit width, delta coding, run-length coding, checkpoint table, multiplier encoding or
  per-tile compression for the on-disk data. The claim in the task prompt that the sources might describe
  these is not supported by what I read.

### 2.2 Classic PVS storage (background, TELLER)

- STATED (TELLER Sec. 2): scene is a k-d tree (BSP with axial splits) whose cells coincide with major faces.
  Portals (non-opaque parts of shared boundaries) are enumerated and stored with each leaf cell, along with an
  identifier of the neighbouring cell the portal leads to.
- STATED (TELLER Sec. 3): cell-to-cell visibility by depth-first search of portal sequences, stored per
  source cell as a "stab tree": nodes are visible cells, edges are the stabbed portals; a cell appears once
  per distinct portal sequence reaching it. Storage worst case quadratic in cell count, expected linear
  (Sec. 3 closing remarks).
- STATED (TELLER Sec. 4): at runtime, eye-to-cell visibility is the stab tree of the observer's cell culled
  against the view cone.
- INFERRED: this is the closest published example of a per-cell structure with a (cell id, portal) per
  entry. If a tome contains a per-cell stream of small cell indices, TELLER gives a published precedent for
  per-cell visible-cell sets, though HOW says Umbra 3 does not rely on that at runtime. Treat that stream as
  an open question, not as something the literature explains.

### 2.3 dPVS (AILA)

- STATED (AILA): dPVS is a dynamic spatial database (axis-aligned BSP tree with adjustable split planes,
  nodes split until fewer than 10 objects) plus a visibility solver using hierarchical occlusion maps,
  coverage and depth estimation buffers. Portals are runtime objects with arbitrary shape, and a view frustum
  is shrunk to fit the portal sequence. Precomputed PVS can be supplied by the user as input.
- STATED (AILA): connectivity and vertex data are losslessly compressed, ~4:1.
- INFERRED: nothing here maps onto a baked tome. Only the "axis-aligned BSP with arbitrary split order" idea
  is reusable, and HOW/patent use a median-split k-d tree instead.

### 2.4 TRIM

- STATED (TRIM): it is a from-region PVS computed online by image-space "trim regions" (erosion of
  silhouettes). Viewcell sizes 5 to 30 cm are shown. It uses a scene octree built at load.
- INFERRED: not a source of tome layout. It supports only the general point that conservativeness is obtained
  by shrinking occluders (equivalently, thickening or sealing geometry, as the smallest-hole voxel step does).

---

## 3. Runtime query: what is read and in what order

### 3.1 Order of operations

Assembled from HOW, patent spec and U43:

1. STATED (U43): the engine gives Umbra a camera position (plus frustum); Umbra returns a list of visible
   objects.
2. STATED (patent spec, Fig. 12; HOW "View tree"): locate the cell containing the camera using the view
   tree, a data structure separate from the portal graph.
3. STATED (HOW "Graph traversal"): traverse the cell graph in a "mostly breadth-first" order instead of
   recursive frustum clipping per portal (which can revisit cells once per visible path and be exponential).
4. STATED (HOW): instead of geometric portal clipping, portal rectangles are rasterised into a low
   resolution, 1-bit-per-sample coverage buffer (set bit = unoccluded path to the cell), with half-space
   edge-function tests and hierarchical subdivision of the screen rectangle. Resolution is scalable.
5. STATED (HOW "Occlusion testing"): static objects in a cell are tested during the traversal against the
   coverage buffer at their screen-space bounds. The traversal also writes a depth buffer (cell bounding box
   far distance as depth, 16-bit 128x128) so dynamic objects can be tested afterwards.
6. STATED (HOW): total work memory for traversal, depth buffer and coverage buffer is fixed at 85 KB, small
   enough for the local store of stream processors (Cell/PS3 is the example).

### 3.2 View tree (point location)

- STATED (patent spec, Fig. 12): the view tree is a median-split k-d tree built from the voxelised
  representation. Inner nodes hold a split axis; leaves hold a reference to a cell of the portal graph.
- STATED (patent spec): simplification of the k-d tree: optimise inner nodes by swapping split axes where
  the children are equivalent; collapse sibling leaves that refer to the same cell group.
- STATED (patent spec; HOW): the camera cannot be arbitrarily close to geometry (near plane must not hit it),
  so neighbouring solid voxels and even empty voxels of different cells may be collapsed together while the
  resulting element does not exceed the camera collision radius. Voxel groups where the camera can never be
  (inside walls, under terrain) are simplified away.
- STATED (HOW): large empty regions collapse to axis-aligned entities; two adjacent empty voxels in the same
  cell can be collapsed since storing both adds nothing.
- INFERRED: a breadth-first kd-tree section with leaf references to cells is exactly this view tree. The
  node payload would be small: a split axis and a split position (or a child offset) at inner nodes, a cell
  id at leaves. Because collapses are bounded by the collision radius, the tree may legitimately give the
  "wrong" cell inside thin solids; that is allowed by design.

### 3.3 Why tiles exist at runtime

- STATED (HOW): true breadth-first cell order may not exist because cycles arise among cells built from grid
  cubes. So the graph is stored as box-shaped tiles each holding "tens to hundreds of cells", generated so
  that a simple front-to-back order exists between tiles. Processing is per tile, which also makes data
  access spatially coherent. When every cell of a tile is processed its visibility is final, so per-cell
  resources can be released.
- INFERRED: a tile therefore needs to be self-contained for cell data, and the tile order (front-to-back from
  an arbitrary camera) is probably encoded by the tile tree split order, as in a kd-tree walk. The user's
  "~7 to 100 cells per leaf tile" is consistent with "tens to hundreds".

---

## 4. Tiles and LOD

- STATED (patent spec; HOW "Tiles"): tiles are "spatial computation units" that can be computed
  independently, stored by hashed input, shared and streamed.
- STATED (HOW "Run-time portal culling"): at runtime the graph is stored as box-shaped tiles (tens to
  hundreds of cells) with a derived front-to-back order, forming a "hierarchical tile graph traverse".
- STATED (HOW "Graph simplification"): simplification can be hierarchical; at each level the external
  portals of neighbouring volumes are connected and the combined graph simplified with a lower threshold; this
  also gives LOD versions of occlusion data chosen by distance from the viewpoint.
- STATED (HOW): the view tree is a k-d style tree (patent: median-split k-d tree).
- NOT STATED anywhere: that the tile hierarchy itself is a kd-tree or octree, that leaf tiles are
  "collapsed", or that there are "LOD tiles" or "connecting LOD tiles" as named structures. These names
  appear only in the user's decoded notes.
- INFERRED: the best reading of the literature is that a "tile" in the file is the unit the HOW article calls
  a tile, the tile hierarchy is the "hierarchical tile graph", and higher-level nodes of that hierarchy are
  the "LOD" versions made by hierarchical simplification (cells merged, thresholds relaxed, external portals
  re-connected). That would make "connecting" data between LOD levels the re-connected external portals. This
  is a hypothesis only.
- INFERRED: a breadth-first kd-tree of tiles gives a natural front-to-back order (visit near child first on
  each split), which matches the HOW requirement of a simple front-to-back tile order.
- STATED (P177): hierarchical occluders use a bounding volume hierarchy with a simplified occluder per node
  and dilation of voxels (an outside voxel next to an inside voxel becomes inside) so that levels transition
  smoothly. This is a different system (occluder meshes) and only an analogy for LOD in the cell graph.

---

## 5. Occluder simplification by planar sections (P177)

Brief. This patent is about producing small conservative occluder meshes, not the tome.

- STATED (P177): input is a triangle soup. Voxelise: every voxel starts OUTSIDE, voxels touched by a triangle
  (AABB test) become INSIDE; remaining OUTSIDE voxels are split into 6-connected components by flood fill and
  components not touching the grid boundary become INSIDE; a closed 2-manifold voxel mesh is built from faces
  between INSIDE and OUTSIDE.
- STATED (P177): voxel resolution is chosen from the allowed Euclidean error; resolution sets a natural
  feature size so holes below it get filled (error-bounded).
- STATED (P177): many randomly oriented candidate planes (independent of the view frustum) are cut through
  the voxelisation. Each planar slice of a solid is a conservative occluder. Directions and depths are binned,
  one slice per bin, keeping the slice of maximal area. Slices are rasterised with an orthographic projection
  and stencil counting.
- STATED (P177): edge loops are extracted from the slice bitmaps, holes joined to the enclosing boundary,
  and each loop simplified with Ramer-Douglas-Peucker at a tolerance matching the voxel size.
- STATED (P177): the occlusion measure is the integral over directions of the integral of the area of the
  projection eroded by disks of radius r, computed through a Euclidean distance transform (jump flooding) and a
  Riemann sum. Polygons get a progressive simplification chain (greedy vertex collapse) and a cut across the
  chains is chosen to maximise the measure under a triangle budget. The occluder is the union of the selected
  planes.
- STATED (P177): the example occluder has 64 triangles, 1.3% of the original. Hierarchical use via a BVH.
- INFERRED: relevance to the tome is low. The shared ideas are voxelise-then-conservatively-seal, and
  resolution as an error bound.

---

## 6. Glossary

| Term | Meaning in the sources |
|---|---|
| tome | not used in any source (Umbra product term for the data; sources say "occlusion data", U43 and HOW) |
| occlusion data | Unity's name for baked Umbra data: voxel-derived cells, portals and "a few other important bits" (U43) |
| cell | node of the graph: connected region of empty voxels, later merged groups (patent, HOW). Also "view cell" in HOW |
| cell group | cell grown by merging neighbours in the patent's simplification |
| portal | 2D rectangle between cells; edge of the graph. Stored as axis-aligned bounds of empty-voxel intersection with a cube face (HOW) |
| voxel, solid, empty | cube of the smallest-hole size; solid if it intersects geometry |
| smallest hole | voxel size (input resolution) |
| smallest occluder | output resolution; sets cell size (U43) |
| initial cell size | side length of initial cells in voxels (patent) |
| feature size | size of occlusion detail that simplification may discard (patent) |
| backface threshold | percent of back-facing visible occluder allowed before a cell is stripped (U43) |
| occlusion value / measure | portal area times ratio of occluded sample rays (patent); portal occlusion score (HOW) |
| view tree | median-split k-d tree from point to cell (patent, HOW) |
| tile | spatial computation unit and box-shaped runtime graph chunk with tens to hundreds of cells (patent, HOW) |
| tile graph | hierarchical graph of tiles with front-to-back order (HOW) |
| coverage buffer | 1-bit per sample low resolution buffer of rasterised portals (HOW) |
| depth buffer | 16-bit 128x128 output of the traversal (HOW) |
| CPG generator | the preprocess component that builds the cell and portal graph (patent) |
| occludee, static target object | object assigned to a cell at bake time (HOW) |
| stab tree | TELLER structure: tree of cells reachable through portal sequences with sightlines |
| PVS, eye-to-cell | per-cell visible set; view-cone limited subset (TELLER) |
| spatial database | dPVS hierarchical scene database (AILA) |
| trim region | image-space silhouette erosion for from-region visibility (TRIM) |
| BVH occluder hierarchy | P177 hierarchy of simplified occluders |
| Not found in sources | gate, cluster, collapsed leaf tile, LOD tile, connecting LOD tile |

---

## 7. Testable hypotheses for a binary format

Each is falsifiable against the decoded sample files. H-numbers are for reference only.

1. **Cell boxes are the AABB of a cell's empty voxels, with edges on the cube grid.**
   Source: patent spec (cell metadata AABB of empty voxels); HOW (cubes subdivide the scene). Test: every
   cell box edge is a multiple of the grid pitch (128 in the user's data), except edges set by solid geometry
   inside a cube, which would lie on multiples of the voxel size (16).

2. **One cube can hold several cells (disconnected empty regions), so several cell boxes can overlap in
   plan.** Source: HOW "Initial cell generation" (three distinct areas in one cube). Test: look for cell
   boxes that intersect each other or share a cube-aligned footprint, and for cubes with more than one
   cell.

3. **Face records are portals: a rectangle lying on a cube face plane plus the neighbour cell id, stored on
   both sides.** Source: HOW (portal rectangle on cube face, matched to neighbour portal across the face);
   patent spec (portals between neighbouring cells). Test: the record count is even; for each record there is
   a mirror record in the neighbour with the same rectangle on the same plane and the roles swapped; extents
   lie within the grid-aligned face and have 16-unit granularity.

4. **No portal exists between a cell and solid voxels.** Source: patent spec Fig. 7 discussion. Test: a
   cell face on a solid boundary has no face record.

5. **A cell's (start, count) range in the global value array is its portal list or an equivalent per-cell
   neighbour list.** Source: TELLER (portals stored with each leaf cell with the neighbour id); HOW.
   Test: count equals the number of face records of that cell; decoded target indices equal the neighbour
   ids of the face records.

6. **Merged (simplified) cells exist as groups that are not boxes, so the box list is either pre-merge or
   carries a cell-to-group indirection.** Source: patent spec (merged cells no longer simple shapes); HOW.
   Test: leaf cell ids in the kd-tree (view tree) map many-to-one to graph cell ids, or the box list has
   more entries than distinct graph nodes.

7. **The breadth-first kd-tree is the view tree: inner node = axis plus split position, leaf = cell id.**
   Source: patent spec Fig. 12; HOW "View tree". Test: walking the tree with a point inside a cell box
   returns that cell; sibling leaves with the same cell never occur (they were collapsed).

8. **Leaf collapse is bounded by the camera collision radius.** Source: patent spec; HOW. Test: leaf extents
   of collapsed regions never exceed one fixed size across the file, and at least some leaf boxes contain
   solid space (point location in thin walls returns a neighbouring cell).

9. **Tile bounds are boxes; cells of a tile are stored contiguously in that tile's block.** Source: HOW
   (box-shaped tiles holding tens to hundreds of cells, processed per tile). Test: the cell boxes in a leaf
   tile block all lie inside the tile box, and no cell index range crosses tiles.

10. **Tile order gives front-to-back by kd split order.** Source: HOW (simple front-to-back order between
    tiles). Test: for each tile-tree split, the two children are separated by a plane, so the relative visit
    order for any camera side is determined by one comparison per split; no extra per-tile order table exists.

11. **Cells with mostly back-facing occluder view are absent.** Source: U43 (backface threshold strips
    cells). Test: if the bake used a threshold below 100, empty regions under terrain or inside walls have no
    cell, and view-tree leaves there carry a null or sentinel cell value.

12. **Object references live in per-cell metadata, as indices into a shared object table, with objects in
    solid voxels attached to adjacent empty cells.** Source: patent spec (cell metadata references static
    objects, solid-voxel objects attached to neighbouring empty cells). Test: some object appears in several
    cells; every object index is below the object table length; objects embedded in walls appear in the
    cells on both sides.

13. **A hierarchy above leaf tiles stores a coarser, merged graph (LOD), with external portals re-connected
    across tile boundaries.** Source: HOW (hierarchical simplification, LOD outputs, reconnecting external
    portals). Test: upper-level nodes contain fewer cells per volume than leaves; their portal records
    reference cells in two different tiles; cell counts decrease with level.

14. **The per-cell stream of small cell indices with a 4-bit code is not described in any source, so treat it
    as a Umbra-specific data field and test the PVS reading directly.** Source: TELLER (stab-tree cell sets);
    HOW (contrast: runtime portal rasterisation rather than precomputed sets). Test: for a cell A, the
    indices in its stream should be cells within line of sight through portals (mutual visibility roughly
    symmetric, subset of the graph reachable from A). If they are not reachable or are not symmetric, they are
    not visible-cell sets.

15. **Parameters are stored in the file or implied by it: smallest hole and smallest occluder (and thus the
    unit sizes 16 and 128) are the voxel and cube sizes.** Source: U43; patent spec. Test: the header or
    first tile contains values equal to these sizes, or all coordinates in the file are multiples of 16
    with the cube pitch 128 recoverable from the grid structure.

---

## 8. Caveats for the next reader

- The patents describe a general method and a 2D worked example. They do not say any data is stored in the
  form H1 to H15 propose. The links are my inference.
- HOW says Umbra 3 does not store per-cell lists of visible cells; it stores a portal graph and resolves
  visibility at runtime. If the decoded stream of small cell indices really is a per-cell visible set, it may
  be an addition of a later Umbra version (not covered by these sources) or a different structure, such as a
  per-cell ordering or adjacency list for the traversal. Do not treat the literature as confirming it.
- The sources are 2012 to 2017 (patents), Dec 2013 (U43), the Umbra 3 era (HOW, undated, reposted 2021).
  A game that shipped its tome format earlier or later may differ.

---

## 9. Checks against the decoded tomes

Run on random samples of the 2846 tomes (flag 1 blocks with 3 or more cells).

- **H3 (portals mirrored on both sides): partly.** 70% of 3.66 million directed cell pairs have a mirror
  pair (neighbour, opposite face, same cell) in the other cell. The sides are not symmetric in general:
  only 9 of 8687 blocks are fully symmetric. Mirrors are most common on Z faces (75%) and X and Y faces
  are about 63%. So portals are not stored once per side as a rule. The unmirrored third is unexplained
  (candidates: the second record type, or portals stored from one cell only when one side is a larger
  merged cell).
- **H5 (a cell's `(a, b)` range counts its portals): false.** `b` equals the cell's internal face record count
  for only 4% of cells (22445 of 505129). The `(a, b)` range is therefore not a portal list. This agrees
  with the earlier reading that it indexes a visible target list.
- **H14 (per-cell stream of cell indices is a visibility set): untested** until the grouping of region C is known.
