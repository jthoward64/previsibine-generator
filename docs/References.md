<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# References

This document lists published work on the subjects of this repository: visibility from regions, cells and
portals, voxels, and precombines and previs in Fallout 4.

## Cells and portals

- Seth J. Teller, Carlo H. Séquin. *Visibility Preprocessing for Interactive Walkthroughs*. SIGGRAPH 1991.
  Divides a building into cells joined by portals and works out which cells see each other.
- Denis Haumont, Olivier Debeir, François Sillion. *Volumetric Cell-and-Portal Generation*. Computer
  Graphics Forum 22(3), 2003. Finds cells and portals from a volume of distances to the geometry.
- Umbra Software. *Conservative cell and portal graph generation*. US Patent 8,988,431, filed 2012, granted
  2015. Describes a graph of cells and portals made from voxels and simplified by joining cells.
- Umbra Software. *Conservative cell and portal graph generation*. US Patent 9,342,924, filed 2015, granted
  2016. A divisional of the patent above with other claims.
- Umbra Software. *Techniques for automatic occluder simplification using planar sections*. US Patent
  9,691,177, filed 2014, granted 2017. Describes simpler occluders made from planar sections of a model.

## Umbra and occlusion culling in games

- Timo Aila, Ville Miettinen. *dPVS: An Occlusion Culling System for Massive Dynamic Environments*. IEEE
  Computer Graphics and Applications 24(2), 2004. Describes a culling system for scenes that change.
- *Introduction to Occlusion Culling*. Umbra. An article on culling methods and on how Umbra 3 builds and
  queries its cells and portals.
- *Occlusion culling in Unity 4.3: The basics*. Unity blog, 2013. Explains the settings of a bake and their
  effects.
- *Solving Visibility and Streaming in The Witcher 3: Wild Hunt with Umbra 3*. Game Developers Conference,
  2014. A talk on visibility data for a large open world.

## View cells and visible sets

- Oliver Mattausch, Jiří Bittner, Michael Wimmer. *Adaptive Visibility-Driven View Cell Construction*.
  Eurographics Symposium on Rendering, 2006. Builds a hierarchy of view cells from what is visible, to lower
  rendering cost.
- Oliver Mattausch, Jiří Bittner, Peter Wonka, Michael Wimmer. *Optimized Subdivisions for Preprocessed
  Visibility*. Graphics Interface, 2007. Divides view space and objects together.
- Michiel van de Panne, A. James Stewart. *Effective Compression Techniques for Precomputed Visibility*.
  Eurographics Workshop on Rendering, 1999. Compresses tables of what is visible from where.

## Sampling visibility

- Jiří Bittner, Oliver Mattausch, Peter Wonka, Vlastimil Havran, Michael Wimmer. *Adaptive Global Visibility
  Sampling*. ACM Transactions on Graphics 28(3), 2009. Uses each ray for all view cells it crosses.
- Thomas Koch, Michael Wimmer. *Guided Visibility Sampling++*. Proceedings of the ACM on Computer Graphics
  and Interactive Techniques 4(1), 2021. Samples visible sets with rays guided by earlier hits.
- Philip Voglreiter and others. *Trim Regions for Online Computation of From-Region Potentially Visible
  Sets*. ACM Transactions on Graphics 42(4), 2023. Works out what is visible from a region.
- Xiangyu Wang and others. *NeuralPVS: Learned Estimation of Potentially Visible Sets*. SIGGRAPH Asia 2025.
  Predicts visible sets with a neural network.

## Voxels

- Jian Huang, Roni Yagel, Vassily Filippov, Yair Kurzion. *An Accurate Method for Voxelizing Polygon
  Meshes*. IEEE Symposium on Volume Visualization, 1998. Gives the thickness at which a voxel surface has no
  leaks.
- Michael Schwarz, Hans-Peter Seidel. *Fast Parallel Surface and Solid Voxelization on GPUs*. ACM
  Transactions on Graphics 29(6), 2010. Tests triangles against voxels on a GPU.
- Samuli Laine. *A Topological Approach to Voxelization*. Computer Graphics Forum 32(4), 2013. Defines
  voxel surfaces by the lines they must stop.

## Fallout 4

- *Precombine Previs Deep Dive*. Modding guide, updated 2026. Describes precombines and previs from a mod
  author's side. It is the source of the behaviour of the game that the other documents list as unconfirmed.
