// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

namespace pvb
{
	/// Makes the CK open geometry files so that they can be moved while it has them open, as it does from the load of a plugin
	/// until it ends. For before the first plugin is loaded. False if the CK has no such import
	bool ShareGeometryFiles() noexcept;
}
