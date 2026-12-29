// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <exception>
#include <mutex>
#include <string>

namespace pvb
{
	/// Keeps the first exception of callbacks, which must not throw into the library. Safe to use from many threads
	class FirstFailure
	{
	public:
		/// What the call returns, or false if it throws
		template <class F>
		bool Try(F&& call) noexcept
		{
			try
			{
				return call();
			}
			catch (const std::exception& e)
			{
				const std::scoped_lock lock(_lock);
				if (_reason.empty())
					_reason = e.what();
				return false;
			}
		}

		/// Empty for none
		std::string Reason() const
		{
			const std::scoped_lock lock(_lock);
			return _reason;
		}

	private:
		mutable std::mutex _lock;
		std::string _reason;
	};
}
