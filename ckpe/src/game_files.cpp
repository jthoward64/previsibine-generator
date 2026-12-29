// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#include "game_files.h"

#include <windows.h>

#include <algorithm>
#include <array>
#include <format>

#include <CKPE.Common.Relocation.h>
#include <EditorAPI/IDs.h>

namespace pvb
{
	namespace
	{
		/// What a PvbBytes holds on to: one of them
		struct Lent
		{
			std::unique_ptr<const MappedFile> File;
			std::unique_ptr<std::byte[]> Unpacked;
		};

		constexpr std::size_t IndexStart = 24;

		/// Of a file in an archive
		struct Record
		{
			std::size_t Size, FirstChunk, ChunkSize;
			std::uint8_t Chunks;

			Record(Bytes archive, std::size_t at, bool texture) :
				FirstChunk(at + (texture ? 24 : 16)), ChunkSize(texture ? 24 : 20), Chunks(pvb::Read<std::uint8_t>(archive, at + 13))
			{
				Size = FirstChunk - at + Chunks * ChunkSize;
			}
		};

		std::string Lower(std::string_view text)
		{
			std::string lower(text);
			std::ranges::transform(lower, lower.begin(), [](char c) { return c == '/' ? '\\' : c >= 'A' && c <= 'Z' ? static_cast<char>(c + 32) : c; });
			return lower;
		}

		std::array<std::uint32_t, 37> DdsHeader(Bytes archive, std::size_t record)
		{
			const auto height = pvb::Read<std::uint16_t>(archive, record + 16), width = pvb::Read<std::uint16_t>(archive, record + 18);
			const auto mips = pvb::Read<std::uint8_t>(archive, record + 20), format = pvb::Read<std::uint8_t>(archive, record + 21);
			const bool cube = pvb::Read<std::uint16_t>(archive, record + 22) & 1;
			return {
				// magic, size, flags (caps, height, width, pixel format, mips), height, width, pitch, depth, mips, unused
				0x20534444, 124, 0x21007, height, width, 0, 0, mips, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
				// pixel format: size, flags (four CC), "DX10", masks
				32, 4, 0x30315844, 0, 0, 0, 0, 0,
				// caps (texture, mips, complex), caps 2 (cube, all faces), unused
				0x401008, cube ? 0xFE00u : 0u, 0, 0, 0,
				// format, dimension (2D), flags (cube), array size, alpha mode
				format, 3, cube ? 4u : 0u, 1, 0
			};
		}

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
				throw std::runtime_error("a packed file is damaged");
		}
	}

	std::filesystem::path PathOf(PvbStr path)
	{
		return std::u8string_view(reinterpret_cast<const char8_t*>(path.ptr), path.len);
	}

	bool Lend(const std::filesystem::path& path, PvbBytes& out)
	{
		auto file = MappedFile::Open(path);
		if (!file)
			return false;
		const auto data = file->Data();
		out = { reinterpret_cast<const std::uint8_t*>(data.data()), data.size(), new Lent{ std::move(file), nullptr } };
		return true;
	}

	void Release(void*, PvbBytes bytes)
	{
		delete static_cast<Lent*>(bytes.handle);
	}

	GameFiles::GameFiles(const LoadOrder& order) :
		_folder(CkFolder() / "Data")
	{
		std::vector<std::filesystem::path> game;
		for (const auto& file : std::filesystem::directory_iterator(_folder))
		{
			const auto name = Lower(file.path().filename().string());
			if (name.starts_with("fallout4 - ") && name.ends_with(".ba2") && name != "fallout4 - nvflex.ba2")
				game.push_back(file.path());
		}
		std::ranges::sort(game, {}, [](const auto& path) { return Lower(path.filename().string()); });
		std::ranges::for_each(game, [&](const auto& path) { Add(path); });
		for (const auto& plugin : order.Plugins())
			for (const auto kind : { " - Main.ba2", " - Textures.ba2" })
			{
				const auto stem = std::filesystem::path(plugin.Name).stem().string();
				if (const auto path = _folder / (stem + kind); Lower(stem) != "fallout4" && std::filesystem::exists(path))
					Add(path);
			}
	}

	void GameFiles::Add(const std::filesystem::path& path)
	{
		try
		{
			auto file = MappedFile::Open(path);
			if (!file)
				throw std::runtime_error("it is gone");
			const auto data = file->Data();
			const auto version = pvb::Read<std::uint32_t>(data, 4);
			const auto format = Text(data, 8, 4);
			// later versions are other games'
			if (Text(data, 0, 4) != "BTDX" || (version != 1 && version != 7 && version != 8) || (format != "GNRL" && format != "DX10"))
				throw std::runtime_error("it is no Fallout 4 archive");
			const bool texture = format == "DX10";
			auto name = static_cast<std::size_t>(pvb::Read<std::uint64_t>(data, 16));
			auto at = IndexStart;
			for (auto left = pvb::Read<std::uint32_t>(data, 12); left; left--)
			{
				const std::size_t size = pvb::Read<std::uint16_t>(data, name);
				_packed.insert_or_assign(Lower(Text(data, name + 2, size)), Packed{ data, at, texture });
				name += 2 + size;
				at += Record(data, at, texture).Size;
			}
			_archives.push_back(std::move(file));
		}
		catch (const std::runtime_error& e)
		{
			throw std::runtime_error(std::format("{}: {}", path.filename().string(), e.what()));
		}
	}

	bool GameFiles::Unpack(const Packed& packed, PvbBytes& out)
	{
		const Record record(packed.Archive, packed.At, packed.Texture);
		struct Chunk
		{
			std::uint64_t Offset;
			std::uint32_t Packed, Size;
		};
		const auto chunk = [&](std::size_t i) { return pvb::Read<Chunk>(packed.Archive, record.FirstChunk + i * record.ChunkSize); };
		if (!packed.Texture && record.Chunks == 1 && chunk(0).Packed == 0)
		{
			const auto stored = Part(packed.Archive, chunk(0).Offset, chunk(0).Size);
			out = { reinterpret_cast<const std::uint8_t*>(stored.data()), stored.size(), nullptr };
			return true;
		}

		const auto header = packed.Texture ? DdsHeader(packed.Archive, packed.At) : decltype(DdsHeader({}, 0)){};
		const auto start = packed.Texture ? sizeof(header) : 0;
		auto size = start;
		for (std::size_t i = 0; i < record.Chunks; i++)
			size += chunk(i).Size;
		auto lent = std::make_unique<Lent>(nullptr, std::make_unique_for_overwrite<std::byte[]>(size));
		std::memcpy(lent->Unpacked.get(), header.data(), start);
		for (std::size_t i = 0, to = start; i < record.Chunks; to += chunk(i++).Size)
		{
			const auto [offset, length, whole] = chunk(i);
			const std::span target(lent->Unpacked.get() + to, whole);
			const auto from = Part(packed.Archive, offset, length ? length : whole);
			if (length)
				Inflate(from, target);
			else
				std::ranges::copy(from, target.begin());
		}
		out = { reinterpret_cast<const std::uint8_t*>(lent->Unpacked.get()), size, lent.get() };
		lent.release();
		return true;
	}

	bool GameFiles::Read(PvbStr path, PvbBytes& out) const
	{
		if (Lend(_folder / PathOf(path), out))
			return true;
		const auto packed = _packed.find(Lower({ reinterpret_cast<const char*>(path.ptr), path.len }));
		return packed != _packed.end() && Unpack(packed->second, out);
	}

	PvbAssets GameFiles::Assets()
	{
		return {
			.ctx = this,
			.read = [](void* ctx, PvbStr path, PvbBytes* out)
			{
				auto& files = *static_cast<GameFiles*>(ctx);
				return files._failure.Try([&]
				{
					try
					{
						return files.Read(path, *out);
					}
					catch (const std::exception& e)
					{
						throw std::runtime_error(std::format("{}: {}", PathOf(path).string(), e.what()));
					}
				});
			},
			.release = &Release,
		};
	}
}
