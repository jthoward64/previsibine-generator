// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <atomic>
#include <filesystem>
#include <memory>
#include <string>
#include <thread>

#include "load_order.h"
#include "plugin_file.h"
#include "snapshot.h"

namespace pvb
{
	/// The combined meshes and the tome of an interior, made on a thread of its own for the active plugin. The files wait in a
	/// staging folder beside the CK until the plugin has the records for them
	class Build
	{
	public:
		using Cell = CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL;

		/// For the CK's main thread. Saves the active plugin first. Throws std::runtime_error, with the reason for the user, if it
		/// cannot start
		Build(HWND main, const Cell& interior, std::string name);

		/// Cancels, and waits
		~Build();
		Build(const Build&) = delete;
		Build& operator=(const Build&) = delete;

		/// The run ends when the generator has its next file ready
		void Cancel() noexcept { _cancelled = true; }
		bool Cancelled() const noexcept { return _cancelled; }

		std::size_t Files() const noexcept { return _files; }
		bool Ended() const noexcept { return _ended; }

		/// Once it has ended; the reason it failed, or empty
		const std::string& Failure() const noexcept { return _failure; }

		/// Once it has succeeded: writes the results to the cell, saves the plugin and moves the files to the Data folder. Returns
		/// a report. For the CK's main thread, with the interior that is open or null. Throws std::runtime_error, with the reason
		/// for the user, if any of it fails
		std::string Install(HWND main, Cell* open);

	private:
		void Run() noexcept;
		void Make();
		void Write(const PvbFile& file);
		const PvbCellOut& Made() const;
		/// Throws if the plugin on disk does not have the results
		void CheckSaved(std::uint16_t date) const;
		/// Throws if the plugin has previs for another cell, as its cells share a geometry file
		void CheckOthers(const PluginFile& plugin) const;

		std::string _name;
		LoadOrder _order;
		std::string _plugin;
		FileIds _ids;
		std::uint32_t _cell;
		Snapshot _snapshot;
		std::filesystem::path _folder;
		std::atomic<std::size_t> _files = 0;
		std::atomic<bool> _cancelled = false, _ended = false;
		std::string _failure;
		std::shared_ptr<PvbResult> _result;
		double _seconds = 0;
		std::jthread _thread;
	};
}
