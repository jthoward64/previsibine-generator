// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>
#include <map>
#include <span>
#include <unordered_map>
#include <utility>
#include <vector>

#include "load_order.h"

namespace CKPE::Fallout4::EditorAPI::Forms
{
	class TESObjectCELL;
	class TESWorldSpace;
}

namespace pvb
{
	using Cell = CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL;
	using World = CKPE::Fallout4::EditorAPI::Forms::TESWorldSpace;
	using Grid = std::pair<int, int>;

	/// Every cell of the loaded plugins, which the CK has in memory with its references whether it is open or not. For the CK's
	/// main thread
	class Cells
	{
	public:
		struct Place
		{
			Cell* Form;
			/// Null for an interior
			const World* In;
			Grid At;
		};

		Cells();

		/// Null for none, as below
		const Place* Find(std::uint32_t form) const;
		const Place* Find(const World* world, Grid at) const;

	private:
		std::unordered_map<std::uint32_t, Place> _places;
		std::map<std::pair<const World*, Grid>, std::uint32_t> _grid;
	};

	/// What to build of cells
	struct Parts
	{
		bool Meshes = true, Previs = true;
		/// Previs for the cells marked No Previs, too
		bool Marked = false;
	};

	/// The cells to give the generator for some interiors and exterior clusters
	class Selection
	{
	public:
		struct Chosen
		{
			Cells::Place Cell;
			bool Precombine, Previs;
		};

		/// Of the interiors, and the clusters of the exteriors, with these form ids. `beside` are those that are built with them, both
		/// parts of each
		Selection(const Cells& cells, const LoadOrder& order, std::span<const std::uint32_t> forms, Parts what = {}, std::span<const std::uint32_t> beside = {});

		/// Interiors, then exteriors by row
		const std::vector<Chosen>& All() const noexcept { return _chosen; }

		/// Those of which any cell is built; the others are left out
		std::size_t Interiors() const noexcept { return _interiors; }
		std::size_t Clusters() const noexcept { return _clusters; }

		/// Cells that could have previs if they were not marked No Previs
		std::size_t Marked() const noexcept { return _marked; }

	private:
		std::vector<Chosen> _chosen;
		std::size_t _interiors = 0, _clusters = 0, _marked = 0;
	};
}
