// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace pvb
{
	/// Names of generator settings and their values as JSON, in the order of the file
	using Settings = std::vector<std::pair<std::string, std::string>>;

	/// The "set" object of a config file of the CLI: JSON that can have comments and trailing commas. Throws std::runtime_error,
	/// with the line, if it is not that or has anything else
	Settings ParseSettings(std::string_view text);
}
