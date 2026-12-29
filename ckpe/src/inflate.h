// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include "bytes.h"

namespace pvb
{
	/// Unpacks zlib data that gives exactly the bytes asked for; throws std::runtime_error if it does not. For any thread
	void Inflate(Bytes from, std::span<std::byte> to);
}
