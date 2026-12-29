// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <optional>
#include <string>

#include "cells.h"

namespace pvb
{
	struct Question
	{
		std::string Text;
		/// Cells marked No Previs
		std::size_t Marked;

		/// Cells that can be left out
		struct Others
		{
			std::string Text;
			/// With them
			std::size_t Marked;
		};
		std::optional<Others> More = {};
	};

	struct Answer
	{
		Parts What;
		bool More;
	};

	/// Asks what to build of cells, in a window that is open until it is answered; none if cancelled
	std::optional<Answer> Ask(HWND owner, const char* title, const Question& question);
}
