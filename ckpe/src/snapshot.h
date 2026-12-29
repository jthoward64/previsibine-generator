// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <memory_resource>
#include <span>
#include <string_view>

#include <pvb.h>

namespace CKPE::Fallout4::EditorAPI::Forms
{
	class TESObjectCELL;
}

namespace pvb
{
	/// A copy of an interior as the CK holds it, unsaved edits included. Form ids are those of the CK's load order.
	class Snapshot
	{
	public:
		Snapshot() = default;
		Snapshot(const Snapshot&) = delete;
		Snapshot& operator=(const Snapshot&) = delete;

		/// False, with the reason in the log, if the CK's memory is not laid out as expected. For the CK's main thread
		bool Read(const CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL& interior) noexcept;

		/// Valid as long as the snapshot
		const PvbCell& Cell() const noexcept { return _cell; }

	private:
		friend class Reader;

		std::pmr::monotonic_buffer_resource _memory;
		PvbCell _cell{};
	};

	/// Writes a cell as text, one record a line and one field a tab
	bool Dump(const PvbCell& cell, const char* path);
}
