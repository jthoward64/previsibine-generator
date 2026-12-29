// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>
#include <unordered_set>
#include <vector>

#include "bytes.h"

namespace pvb
{
	/// The rows of a plugin's .cdx file with those of an earlier one that are of something else: any but the tome of a cell that
	/// has one of either kind in the new file. The earlier one can be of when the plugin had other masters; `forms` are the cells
	/// and worldspaces it has records of now. Throws std::runtime_error if either is damaged
	std::vector<std::byte> MergeIndex(Bytes made, Bytes earlier, const std::unordered_set<std::uint32_t>& forms);
}
