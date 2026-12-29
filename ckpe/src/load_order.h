// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>
#include <filesystem>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace CKPE::Fallout4::EditorAPI
{
	class TESFile;
}

namespace pvb
{
	/// The folder of CreationKit.exe
	std::filesystem::path CkFolder();

	/// The plugins the CK has loaded
	class LoadOrder
	{
	public:
		struct Plugin
		{
			std::string Name;
			/// The lowest form id of its own
			std::uint32_t First;
			bool Active;
			const CKPE::Fallout4::EditorAPI::TESFile* File;

			bool Light() const noexcept { return First >> 24 == 0xFE; }
			std::uint32_t OwnBits() const noexcept { return Light() ? 0xFFF : 0xFFFFFF; }
			bool operator==(const Plugin&) const = default;
		};

		/// For the CK's main thread
		LoadOrder();

		/// The last wins
		const std::vector<Plugin>& Plugins() const noexcept { return _plugins; }

		/// Null for none, as those below
		const Plugin* Find(std::string_view name) const;
		const Plugin* Find(const CKPE::Fallout4::EditorAPI::TESFile* file) const;
		const Plugin* OwnerOf(std::uint32_t form) const;
		const Plugin* Active() const;

		/// The masters the active plugin has once the CK has saved it: all others
		std::vector<std::string> MastersOnSave() const;

		bool operator==(const LoadOrder&) const = default;

	private:
		std::vector<Plugin> _plugins;
	};

	/// The form ids of one plugin file, whose first byte counts its masters
	class FileIds
	{
	public:
		/// The load order must outlive it
		FileIds(const LoadOrder& order, const LoadOrder::Plugin& file, const std::vector<std::string>& masters);

		/// None if the master is not loaded
		std::optional<std::uint32_t> ToLoadOrder(std::uint32_t form) const;

		/// From PVB_UNNAMED on if the file has no such master
		std::uint32_t FromLoadOrder(std::uint32_t form) const;

	private:
		const LoadOrder& _order;
		/// The masters, then the file
		std::vector<const LoadOrder::Plugin*> _plugins;
	};
}
