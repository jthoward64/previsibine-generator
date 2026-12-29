// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "load_order.h"

#include <windows.h>

#include <algorithm>

#include <CKPE.Common.Relocation.h>
#include <CKPE.Utils.h>
#include <EditorAPI/IDs.h>
#include <EditorAPI/T/TESDataHandler.h>

#include "api.h"

namespace pvb
{
	using namespace CKPE;
	using namespace CKPE::Fallout4::EditorAPI;

	namespace
	{
		constexpr std::size_t FileName = 0x78;

		/// Of BSSimpleList
		struct FileNode
		{
			const TESFile* File;
			const FileNode* Next;
		};

		bool Same(std::string_view a, std::string_view b)
		{
			return a.size() == b.size() && _strnicmp(a.data(), b.data(), a.size()) == 0;
		}
	}

	std::filesystem::path CkFolder()
	{
		wchar_t path[MAX_PATH]{};
		GetModuleFileNameW(nullptr, path, MAX_PATH);
		return std::filesystem::path(path).parent_path();
	}

	LoadOrder::LoadOrder()
	{
		const auto& data = *Common::Relocation<const TESDataHandler*>(IDs::TESDataHandler::Instance).Get();
		// every plugin the CK knows, in load order; those loaded also in one of two arrays, by index
		for (auto at = reinterpret_cast<const FileNode*>(data.GetMods()); at; at = at->Next)
		{
			const auto add = [&](const auto& files, std::uint32_t first, int shift)
			{
				for (std::uint32_t i = 0; i < files.size(); i++)
					if (files[i] == at->File)
						_plugins.push_back({ reinterpret_cast<const char*>(at->File) + FileName, first + (i << shift), at->File->IsActive(), at->File });
			};
			if (!at->File)
				continue;
			add(*data.GetLoadedMods(), 0, 24);
			add(*data.GetSmallMods(), 0xFE000000, 12);
		}
	}

	const LoadOrder::Plugin* LoadOrder::Find(std::string_view name) const
	{
		const auto found = std::ranges::find_if(_plugins, [&](const Plugin& p) { return Same(p.Name, name); });
		return found == _plugins.end() ? nullptr : &*found;
	}

	const LoadOrder::Plugin* LoadOrder::Find(const TESFile* file) const
	{
		const auto found = std::ranges::find(_plugins, file, &Plugin::File);
		return found == _plugins.end() ? nullptr : &*found;
	}

	const LoadOrder::Plugin* LoadOrder::OwnerOf(std::uint32_t form) const
	{
		const auto found = std::ranges::find_if(_plugins, [&](const Plugin& p) { return (form & ~p.OwnBits()) == p.First; });
		return found == _plugins.end() ? nullptr : &*found;
	}

	const LoadOrder::Plugin* LoadOrder::Active() const
	{
		const auto found = std::ranges::find_if(_plugins, &Plugin::Active);
		return found == _plugins.end() ? nullptr : &*found;
	}

	std::vector<std::string> LoadOrder::MastersOnSave() const
	{
		std::vector<std::string> masters;
		for (const auto& plugin : _plugins)
			if (!plugin.Active)
				masters.push_back(plugin.Name);
		return masters;
	}

	FileIds::FileIds(const LoadOrder& order, const LoadOrder::Plugin& file, const std::vector<std::string>& masters) :
		_order(order)
	{
		for (const auto& master : masters)
			_plugins.push_back(order.Find(master));
		_plugins.push_back(&file);
	}

	std::optional<std::uint32_t> FileIds::ToLoadOrder(std::uint32_t form) const
	{
		const auto plugin = _plugins[std::min<std::size_t>(form >> 24, _plugins.size() - 1)];
		return plugin ? std::optional(plugin->First | (form & plugin->OwnBits())) : std::nullopt;
	}

	std::uint32_t FileIds::FromLoadOrder(std::uint32_t form) const
	{
		const auto owner = _order.OwnerOf(form);
		if (!owner)
			return PVB_UNNAMED | (form & 0xFFFFFF);
		const auto found = std::ranges::find(_plugins, owner);
		const auto top = found == _plugins.end() ? PVB_UNNAMED : static_cast<std::uint32_t>(found - _plugins.begin()) << 24;
		return top | (form & owner->OwnBits());
	}
}
