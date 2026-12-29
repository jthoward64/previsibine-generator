// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "cells.h"

#include <windows.h>

#include <ranges>
#include <set>
#include <tuple>

#include <CKPE.Common.Relocation.h>
#include <CKPE.Utils.h>
#include <EditorAPI/IDs.h>
#include <EditorAPI/T/TESDataHandler.h>
#include <EditorAPI/T/TESObjectCELL.h>
#include <EditorAPI/T/TESWorldSpace.h>

namespace pvb
{
	using namespace CKPE;
	using namespace CKPE::Fallout4::EditorAPI;

	namespace
	{
		constexpr std::uint32_t NoPrevis = 0x80;
		/// Cells from its centre that the generator reads for a cluster
		constexpr int Reach = 2;

		/// The CK makes cells around one that is opened, where no plugin has any
		bool IsOfPlugin(const Cell& cell)
		{
			const auto files = cell.GetModInfo();
			return cell.HasModified() || (files && files->size);
		}

		int Centre(int v)
		{
			return (v + 1 - ((v + 1) % 3 + 3) % 3);
		}

		Grid CentreOf(Grid at)
		{
			return { Centre(at.first), Centre(at.second) };
		}
	}

	Cells::Cells()
	{
		const auto& data = *Common::Relocation<const TESDataHandler*>(IDs::TESDataHandler::Instance).Get();
		const auto interiors = data.cellList.Data;
		for (std::uint32_t i = 0; i < data.cellList.EmptyRunStart; i++)
			if (const auto cell = interiors[i]; cell && cell->HasInterior())
				_places.insert_or_assign(cell->GetFormID(), Place{ cell, nullptr, {} });
		for (const auto form : data.arrWRLD)
		{
			const auto world = reinterpret_cast<const World*>(form);
			for (const auto& [key, cell] : world->cellMap)
				if (cell && !cell->HasInterior() && IsOfPlugin(*cell))
				{
					const Grid at{ static_cast<std::int16_t>(key >> 16), static_cast<std::int16_t>(key) };
					_places.insert_or_assign(cell->GetFormID(), Place{ cell, world, at });
					_grid.insert_or_assign({ world, at }, cell->GetFormID());
				}
		}
	}

	const Cells::Place* Cells::Find(std::uint32_t form) const
	{
		const auto found = _places.find(form);
		return found == _places.end() ? nullptr : &found->second;
	}

	const Cells::Place* Cells::Find(const World* world, Grid at) const
	{
		const auto found = _grid.find({ world, at });
		return found == _grid.end() ? nullptr : Find(found->second);
	}

	Selection::Selection(const Cells& cells, const LoadOrder& order, std::span<const std::uint32_t> forms, Parts what, std::span<const std::uint32_t> beside)
	{
		// the game names files with the light slot of the cell's plugin, which is not fixed
		const auto named = [&](const Cells::Place& at)
		{
			const auto owner = order.OwnerOf(at.Form->GetFormID());
			return owner && !owner->Light();
		};
		const auto choose = [&](const Cells::Place& at, const Cells::Place* centre, const Parts& what) -> Chosen
		{
			const auto flags = at.Form->GetFormFlags();
			const bool kept = !(flags & Forms::TESForm::fsDeleted);
			return { at, what.Meshes && kept && named(at), what.Previs && kept && (what.Marked || !(flags & NoPrevis)) && centre && named(*centre) };
		};
		const auto count = [&](const Cells::Place& at, const Cells::Place* centre)
		{
			const auto flags = at.Form->GetFormFlags();
			_marked += !(flags & Forms::TESForm::fsDeleted) && (flags & NoPrevis) && centre && named(*centre);
		};

		std::map<std::uint32_t, Parts> interiors;
		std::map<std::uint32_t, std::pair<const World*, std::map<Grid, Parts>>> clusters;
		// the first for a place counts
		const auto add = [&](std::span<const std::uint32_t> all, const Parts& parts)
		{
			for (const auto form : all)
				if (const auto at = cells.Find(form); at && !at->In)
					interiors.try_emplace(form, parts);
				else if (at)
				{
					auto& [world, centres] = clusters[at->In->GetFormID()];
					world = at->In;
					centres.try_emplace(CentreOf(at->At), parts);
				}
		};
		add(forms, what);
		add(beside, {});

		for (const auto& [form, parts] : interiors)
		{
			const auto at = cells.Find(form);
			count(*at, at);
			if (const auto chosen = choose(*at, at, parts); chosen.Precombine || chosen.Previs)
			{
				_chosen.push_back(chosen);
				_interiors++;
			}
		}
		for (auto& [_, cluster] : clusters)
		{
			auto& [world, centres] = cluster;
			for (const auto& [centre, _] : centres)
				for (int dy = -1; dy <= 1; dy++)
					for (int dx = -1; dx <= 1; dx++)
						if (const auto at = cells.Find(world, { centre.first + dx, centre.second + dy }))
							count(*at, cells.Find(world, centre));
			std::erase_if(centres, [&](const auto& entry)
			{
				const auto& [centre, parts] = entry;
				for (int dy = -1; dy <= 1; dy++)
					for (int dx = -1; dx <= 1; dx++)
						if (const auto at = cells.Find(world, { centre.first + dx, centre.second + dy }))
							if (const auto chosen = choose(*at, cells.Find(world, centre), parts); chosen.Precombine || chosen.Previs)
								return false;
				return true;
			});
			_clusters += centres.size();
			// by row
			std::set<Grid> read;
			for (const auto& [x, y] : centres | std::views::keys)
				for (int dy = -Reach; dy <= Reach; dy++)
					for (int dx = -Reach; dx <= Reach; dx++)
						read.emplace(y + dy, x + dx);
			for (const auto& [y, x] : read)
				if (const auto at = cells.Find(world, { x, y }))
				{
					const auto centre = CentreOf(at->At);
					if (const auto parts = centres.find(centre); parts != centres.end())
						_chosen.push_back(choose(*at, cells.Find(world, centre), parts->second));
					else
						_chosen.push_back({ *at, false, false });
				}
		}
	}
}
