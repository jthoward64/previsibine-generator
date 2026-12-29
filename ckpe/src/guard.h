// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <windows.h>

#include <exception>

#include <CKPE.Logger.h>

namespace pvb
{
	// apart, as a function with __try cannot have objects to destroy
	template <class F>
	bool Caught(const char* what, F& call)
	{
		try
		{
			call();
			return true;
		}
		catch (const std::exception& e)
		{
			CKPE::_ERROR("[pvb] %s failed: %s", what, e.what());
			return false;
		}
	}

	/// For calls that use the CK's memory: one that is not laid out as expected must not end the CK. False, with the reason in the
	/// log, if the call failed
	template <class F>
	bool Guarded(const char* what, F&& call) noexcept
	{
		__try
		{
			return Caught(what, call);
		}
		__except (EXCEPTION_EXECUTE_HANDLER)
		{
			CKPE::_ERROR("[pvb] %s failed: exception %08X", what, GetExceptionCode());
			return false;
		}
	}
}
