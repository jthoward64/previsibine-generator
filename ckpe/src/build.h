// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <atomic>
#include <filesystem>
#include <string>
#include <thread>

#include "load_order.h"
#include "snapshot.h"

namespace pvb
{
	/// The combined meshes and the tome of an interior, made on a thread of its own for the active plugin. Its files go to
	/// a staging folder beside the CK
	class Build
	{
	public:
		/// For the CK's main thread. Throws std::runtime_error, with the reason for the user, if it cannot start
		Build(const CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL& interior, std::string name);

		/// Cancels, and waits
		~Build();
		Build(const Build&) = delete;
		Build& operator=(const Build&) = delete;

		/// The run ends when the generator has its next file ready
		void Cancel() noexcept { _cancelled = true; }
		bool Cancelled() const noexcept { return _cancelled; }

		std::size_t Files() const noexcept { return _files; }
		bool Ended() const noexcept { return _ended; }

		/// Once it has ended
		bool Succeeded() const noexcept { return _succeeded; }
		const std::string& Report() const noexcept { return _report; }

	private:
		void Run() noexcept;
		void Make();
		void Write(const PvbFile& file);

		std::string _name;
		LoadOrder _order;
		std::string _plugin;
		Snapshot _snapshot;
		std::filesystem::path _folder;
		std::atomic<std::size_t> _files = 0;
		std::atomic<bool> _cancelled = false, _ended = false;
		bool _succeeded = false;
		std::string _report;
		std::jthread _thread;
	};
}
