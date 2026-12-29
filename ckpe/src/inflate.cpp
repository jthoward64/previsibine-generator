// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "inflate.h"

#include <windows.h>

#include <cstdint>

#include <CKPE.Common.Relocation.h>
#include <EditorAPI/IDs.h>

namespace pvb
{
	void Inflate(Bytes from, std::span<std::byte> to)
	{
		struct Stream
		{
			const std::byte* NextIn;
			std::uint32_t AvailIn, TotalIn;
			std::byte* NextOut;
			std::uint32_t AvailOut, TotalOut;
			const char* Message;
			// CKPE's inflate takes one without a state if it is given all at once, on any thread; zlib's own refuses it
			void* State;
			void* Rest[5];
		};
		constexpr int StreamEnd = 1;
		const auto inflate = reinterpret_cast<int (*)(Stream*, int)>(
			CKPE::Common::Relocation<void*>(CKPE::Fallout4::EditorAPI::IDs::Functions::zlib_inflate).Address());
		Stream stream{ .NextIn = from.data(), .AvailIn = static_cast<std::uint32_t>(from.size()), .NextOut = to.data(), .AvailOut = static_cast<std::uint32_t>(to.size()) };
		if (inflate(&stream, 0) != StreamEnd || stream.TotalOut != to.size())
			throw std::runtime_error("packed data is damaged");
	}
}
