// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <cstddef>
#include <cstring>
#include <span>
#include <stdexcept>
#include <string_view>

namespace pvb
{
	using Bytes = std::span<const std::byte>;

	/// Throws std::runtime_error past the end, as those below
	inline Bytes Part(Bytes data, std::size_t at, std::size_t size)
	{
		if (at > data.size() || size > data.size() - at)
			throw std::runtime_error("it ends too early");
		return data.subspan(at, size);
	}

	template <class T>
	T Read(Bytes data, std::size_t at)
	{
		T value;
		std::memcpy(&value, Part(data, at, sizeof(T)).data(), sizeof(T));
		return value;
	}

	inline std::string_view Text(Bytes data, std::size_t at, std::size_t size)
	{
		return { reinterpret_cast<const char*>(Part(data, at, size).data()), size };
	}
}
