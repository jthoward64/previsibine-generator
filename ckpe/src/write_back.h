// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>

#include "api.h"
#include "cells.h"
#include "load_order.h"

namespace pvb
{
	/// Today, as PCMB and VISI have it
	std::uint16_t Today();

	/// Marks a cell as changed and gives it the combined meshes and previs of a build, whose form ids are those of a file.
	/// `unmark` takes the mark No Previs from one with previs. False, with the reason in the log, if the CK's memory is not laid out as expected. For the CK's main thread
	bool WriteBack(Cell& cell, const PvbCellOut& made, const FileIds& ids, std::uint16_t date, bool unmark) noexcept;
}
