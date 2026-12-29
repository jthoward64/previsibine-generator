// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "active_plugin.h"

#include <algorithm>
#include <filesystem>
#include <format>
#include <stdexcept>
#include <unordered_set>

#include "plugin_file.h"

namespace pvb
{
	namespace
	{
		/// The CELL records of a plugin, by form id in the load order
		template <class F>
		void ForEachCell(const LoadOrder& order, const LoadOrder::Plugin& plugin, F&& call)
		{
			const PluginFile file(CkFolder() / "Data" / plugin.Name);
			const FileIds ids(order, plugin, file.Masters());
			for (const auto group : { "CELL", "WRLD" })
				file.ForEach(group, [&](const PluginFile::Record& record)
				{
					if (record.Type == "CELL")
						if (const auto form = ids.ToLoadOrder(record.Form))
							call(*form, record);
				});
		}
	}

	std::string SaveActive(HWND main)
	{
		// File > Save
		constexpr WPARAM SaveItem = 40127;
		const auto active = [order = LoadOrder()] { return order.Active() ? order.Active()->Name : std::string(); }();
		if (active.empty())
			throw std::runtime_error("No plugin is active. Set one as the active file, or save a new one, and load it.");
		const auto path = CkFolder() / "Data" / active;
		std::error_code missing;
		const auto before = std::filesystem::last_write_time(path, missing);
		SendMessageA(main, WM_COMMAND, SaveItem, 0);
		if (std::error_code error; std::filesystem::last_write_time(path, error) == before || error)
			throw std::runtime_error(std::format("{} could not be saved. Close all other dialogs, because the Creation Kit does not save while one is open.", active));
		return active;
	}

	ActiveCells::ActiveCells(const LoadOrder& order)
	{
		// the game takes only the references of one with this flag
		constexpr std::uint32_t Partial = 0x4000;
		std::unordered_set<std::uint32_t> built;
		if (const auto active = order.Active())
			ForEachCell(order, *active, [&](std::uint32_t form, const PluginFile::Record&) { New.push_back(form); });
		const std::unordered_set<std::uint32_t> all(New.begin(), New.end());
		for (const auto& plugin : order.Plugins())
			ForEachCell(order, plugin, [&](std::uint32_t form, const PluginFile::Record& record)
			{
				if (!all.contains(form) || record.Flags & Partial)
					return;
				if (const auto meshes = record.Field("XCRI"); !record.Field("PCMB").empty() || !record.Field("VISI").empty() ||
					(!meshes.empty() && pvb::Read<std::uint32_t>(meshes, 0) != 0))
					built.insert(form);
			});
		std::erase_if(New, [&](std::uint32_t form) { return built.contains(form); });
		Built.assign(built.begin(), built.end());
	}
}
