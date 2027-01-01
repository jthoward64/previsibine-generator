// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <atomic>
#include <filesystem>
#include <memory>
#include <span>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "load_order.h"
#include "plugin_file.h"
#include "settings.h"
#include "snapshot.h"

namespace pvb
{
	/// The combined meshes and tomes of cells, made on a thread of its own for the active plugin. The files wait in a staging
	/// folder beside the CK until the plugin has the records for them
	class Build
	{
	public:
		/// Of the interiors, and the clusters of the exteriors, with these form ids. For the CK's main thread. Saves the active
		/// plugin first. Throws std::runtime_error, with the reason for the user, if it cannot start
		Build(HWND main, std::vector<std::uint32_t> forms, Parts what);

		/// Cancels, and waits
		~Build();
		Build(const Build&) = delete;
		Build& operator=(const Build&) = delete;

		/// The run ends when the cells and tomes under way are done
		void Cancel() noexcept { _cancelled = true; }
		bool Cancelled() const noexcept { return _cancelled; }

		std::size_t Files() const noexcept { return _files; }
		bool Ended() const noexcept { return _ended; }

		/// Once it has ended; the reason it or the move of the files failed, or empty
		const std::string& Failure() const noexcept { return _failure; }

		/// Once it has succeeded: writes the results to the cells, saves the plugin and starts to move the files to the Data folder,
		/// which can not be cancelled. It has ended again when they are there. For the CK's main thread. Throws std::runtime_error,
		/// with the reason for the user, if any of it fails
		void Install(HWND main);
		bool Installing() const noexcept { return _installing; }

		/// Files moved
		std::size_t Moved() const noexcept { return _moved; }

		/// Once they are all there
		std::string Report() const;

	private:
		void Run() noexcept;
		void Make();
		void Move();
		void Write(const PvbFile& file);
		std::span<const PvbCellOut> Made() const;
		/// Throws if the plugin on disk does not have the results
		void CheckSaved(std::uint16_t date) const;
		/// Keeps the rows of the plugin's index that are not of this build
		void KeepIndex() const;
		/// Form ids of the cells the plugin has combined meshes or previs for in the Data folder
		std::vector<std::uint32_t> BuiltBefore(const PluginFile& plugin) const;
		/// Notes for the next build, and removes what this one leaves unused
		void Remember(std::span<const std::filesystem::path> files);

		Settings _settings;
		LoadOrder _order;
		std::string _plugin;
		FileIds _ids;
		std::vector<std::uint32_t> _forms;
		Parts _what;
		/// Built with them, as the cells of the plugin share a geometry file
		std::vector<std::uint32_t> _beside;
		Snapshot _snapshot;
		/// By form id in the plugin, whether previs is asked for
		std::unordered_map<std::uint32_t, bool> _built;
		/// Cells and worldspaces the plugin has records of
		std::unordered_set<std::uint32_t> _places;
		std::filesystem::path _folder;
		std::atomic<std::size_t> _files = 0, _moved = 0;
		std::atomic<bool> _cancelled = false, _ended = false, _installing = false;
		std::string _failure;
		std::shared_ptr<PvbResult> _result;
		double _seconds = 0;
		std::size_t _meshes = 0, _physics = 0, _kept = 0, _removed = 0;
		std::jthread _thread;
	};
}
