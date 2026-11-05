// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Tír's foliage in Unreal through PCG. The input is the foliage bundle a push carries, format version 1
// (docs/foliage/format.md): foliage.json, one 16-bit linear density PNG per layer (row 0 = the south edge, like the
// heightmap) and instances.bin ("TIRFOL01", u64 count, 24-byte little-endian records: x, y, z, yaw, scale as f32 in
// world metres and degrees, then the layer index as u32).
//
// Per layer: Tír's exact instances become PCG point data (/Game/Tir/Foliage/Points/PCGD_<layer>), read by a PCG
// graph (/Game/Tir/Foliage/Graphs/PCG_<layer>: Load PCG Data Asset -> Static Mesh Spawner) on a PCG Volume over the
// terrain ("TirFoliage <layer>"). The meshes come from the TirFoliageLayers data asset (one place to swap them). The
// density map is imported too (/Game/Tir/Foliage/Density/T_Density_<layer>, linear, no mips, uncompressed) for
// artists who build their own PCG scatter.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"

class ALandscape;
namespace TirBridge
{
	struct FRunLog;
}

/** One record of instances.bin (24 bytes on disk, little-endian). */
struct FTirFoliageInstance
{
	float XM = 0.f;
	float YM = 0.f;
	/** Ground height there, metres (sampled from the height field at foliage.json's height_res). */
	float ZM = 0.f;
	/** Degrees counter-clockwise from east (+x towards +y), 0 <= yaw < 360. */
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
	int64 InstanceCount = 0;
};

/** One foliage import: the landscape the matching height push went to, and the bundle. */
struct FTirFoliageRequest
{
	ALandscape* Landscape = nullptr;
	/** The folder holding foliage.json, the density maps and instances.bin. */
	FString BundleFolder;
	/** foliage.json as read. */
	TSharedPtr<FJsonObject> Manifest;
	bool bSaveAssets = true;
};

/** What a foliage import did, for the ack. */
struct FTirFoliageResult
{
	bool bOk = false;
	/** The layers placed (names as in Tír). */
	TArray<FString> Layers;
	int64 Instances = 0;
	TArray<FString> Warnings;
};

/** Turns a Tír foliage bundle into foliage in the level. */
class ITirFoliageImporter
{
public:
	virtual ~ITirFoliageImporter() = default;
	virtual FTirFoliageResult Import(const FTirFoliageRequest& Request, TirBridge::FRunLog& Log) = 0;
};

class TIRBRIDGE_API FTirPcgFoliageImporter : public ITirFoliageImporter
{
public:
	/** foliage.json's format_version this importer reads. */
	static constexpr int32 FormatVersion = 1;

	virtual FTirFoliageResult Import(const FTirFoliageRequest& Request, TirBridge::FRunLog& Log) override;

	/**
	 * Apply the meshes in TirFoliageLayers to every Tír foliage graph in the level and generate them again (after an
	 * artist changed the data asset). Returns the number of layers regenerated.
	 */
	static int32 RebuildAll(TirBridge::FRunLog& Log);

	/** Read instances.bin; false with OutError for a damaged file. */
	static bool ReadInstances(const FString& Path, TArray<FTirFoliageInstance>& Out, FString& OutError);
};
