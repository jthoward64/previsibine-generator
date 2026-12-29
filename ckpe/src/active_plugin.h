// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <cstdint>
#include <string>
#include <vector>

#include "load_order.h"

namespace pvb
{
	/// Saves the active plugin and returns its name. For the CK's main thread. Throws std::runtime_error, with the reason for the
	/// user, if it is not saved
	std::string SaveActive(HWND main);

	/// Form ids of the cells that the active plugin has a record of
	struct ActiveCells
	{
		/// Those that any plugin gives combined meshes or previs
		std::vector<std::uint32_t> Built;
		std::vector<std::uint32_t> New;

		/// As the plugins are on disk
		explicit ActiveCells(const LoadOrder& order);
	};
}
