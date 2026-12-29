// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstdint>

#include "api.h"
#include "load_order.h"

namespace CKPE::Fallout4::EditorAPI::Forms
{
	class TESObjectCELL;
}

namespace pvb
{
	/// Today, as PCMB and VISI have it
	std::uint16_t Today();

	/// Marks an interior as changed and gives it the combined meshes and previs of a build, whose form ids are those of a file.
	/// False, with the reason in the log, if the CK's memory is not laid out as expected. For the CK's main thread
	bool WriteBack(CKPE::Fallout4::EditorAPI::Forms::TESObjectCELL& interior, const PvbCellOut& made, const FileIds& ids, std::uint16_t date) noexcept;
}
