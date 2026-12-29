// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <memory_resource>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "api.h"
#include "cells.h"
#include "load_order.h"

namespace pvb
{
	/// A copy of cells as the CK holds them, unsaved edits included, but with the object bounds and terrain the plugins have on
	/// disk
	class Snapshot
	{
	public:
		Snapshot() = default;
		Snapshot(const Snapshot&) = delete;
		Snapshot& operator=(const Snapshot&) = delete;

		/// False, with the reason in the log, if a plugin cannot be read or the CK's memory is not laid out as expected. For the
		/// CK's main thread. Form ids are those of the load order, or else of a file
		bool Read(const Selection& selection, const LoadOrder& order, const FileIds* ids = nullptr) noexcept;

		/// Valid as long as the snapshot
		std::span<const PvbCell> Cells() const noexcept { return _cells; }

	private:
		friend class Reader;

		std::pmr::monotonic_buffer_resource _memory;
		std::vector<PvbCell> _cells;
	};

	/// A cell as text, one record a line and one field a tab
	std::string Dump(const PvbCell& cell);
}
