// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Extension point for the next slice: foliage through PCG. The input is Tír's foliage bundle, format version 1
// (docs/foliage/format.md): foliage.json, one 16-bit linear density PNG per layer (row 0 = the south edge, like the
// heightmap) and instances.bin (magic "TIRFOL01", u64 count, 24-byte little-endian records: x, y, z, yaw, scale as
// f32 in world metres and degrees, then the layer index as u32).
//
// Plan (decided): place Tír's exact instances from instances.bin as PCG point data feeding one template graph per
// layer, with a placeholder mesh per layer swappable in one place, so Unreal matches Tír. The density maps are
// imported too (linear, no mips) for artists who want their own PCG scatter. Positions go through the same
// texel-centre remap as the drawn-path splines and are scaled by the push's Size in Unreal; the yaw sign
// (Unreal Yaw = -yaw_deg, since Tír's yaw is counter-clockwise from east) must be confirmed in the first test.
// Compiled now so the interface is fixed; nothing calls it yet.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"

class ALandscape;

/** One record of instances.bin (24 bytes on disk, little-endian). */
struct FTirFoliageInstance
{
	float XM = 0.f;
	float YM = 0.f;
	/** Ground height there, metres (sampled from the height field at foliage.json's height_res). */
	float ZM = 0.f;
	/** Degrees counter-clockwise from east, 0 <= yaw < 360. */
	float YawDeg = 0.f;
	float Scale = 1.f;
	/** The layer's `index` in foliage.json `layers`. */
	uint32 Layer = 0;
};

/** One entry of foliage.json `layers`. */
struct FTirFoliageLayer
{
	int32 Index = 0;
	FString Name;
	/** conifer, broadleaf, shrubs, grass, flowers, rocks or custom. */
	FString Kind;
	/** The density PNG, relative to the bundle folder (must resolve inside it). */
	FString Map;
	double SpacingM = 0.0;
	double ClearanceM = 0.0;
	int64 InstanceCount = 0;
};

/** One foliage import: the landscape the matching height push went to, and the bundle. */
struct FTirFoliageRequest
{
	ALandscape* Landscape = nullptr;
	/** The folder holding foliage.json, the density maps and instances.bin. */
	FString BundleFolder;
	/** foliage.json as read (format_version 1; a reader refuses versions it does not know). */
	TSharedPtr<FJsonObject> Manifest;
	bool bSaveAssets = true;
};

/** What a foliage import did, for the ack. */
struct FTirFoliageResult
{
	bool bOk = false;
	TArray<FString> Layers;
	TArray<FString> Warnings;
};

/** Turns a Tír foliage bundle into foliage in the level. */
class ITirFoliageImporter
{
public:
	virtual ~ITirFoliageImporter() = default;
	virtual FTirFoliageResult Import(const FTirFoliageRequest& Request) = 0;
};

/** The PCG implementation (next slice). Today it reports that foliage is not imported yet. */
class TIRBRIDGE_API FTirPcgFoliageImporter : public ITirFoliageImporter
{
public:
	/** foliage.json's format_version this importer reads. */
	static constexpr int32 FormatVersion = 1;

	virtual FTirFoliageResult Import(const FTirFoliageRequest& Request) override;
};
