// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <memory>
#include <string>

#include "build.h"

namespace pvb
{
	/// The interior that is open, or null
	using OpenInterior = Build::Cell* (*)();

	/// A window that follows a build, can cancel it, installs what it made and logs how it ends. Both are for the CK's main thread
	void ShowProgress(HWND owner, std::string cell, std::unique_ptr<Build> build, OpenInterior open);

	/// Brings the window to the front; false if there is none
	bool ShowProgress();
}
