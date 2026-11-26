// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Tír's foliage in Unreal as instanced meshes. The input is the foliage bundle a push carries, format version 1
// (docs/foliage/format.md): foliage.json, one 16-bit linear density PNG per layer (row 0 = the north edge, like the
// heightmap) and instances.bin ("TIRFOL01", u64 count, 24-byte little-endian records: x, y, z, yaw, scale as f32 in
// world metres and degrees, then the layer index as u32).
//
// Per landscape and layer: Tír's exact instances are kept in a points asset
// (/Game/Tir/Foliage/Points/TirPoints_<landscape key>_<layer>, the key as in MI_Tir_<key>: the landscape's label and a
// short hash of its actor path), and one plain actor "TirFoliage <layer> (<landscape label>)" (outliner folder
// Tir/Foliage, tag TirFoliageLayer:<landscape key>/<layer>) holds one instanced
// component per mesh of the layer's slot in /Game/Tir/TirSetup: an instanced static mesh component for a static
// mesh, an instanced skinned mesh component for a skinned asset (a Megaplants tree). Each instance's mesh is picked
// by weight from a hash of its world position and the layer name; its size, sink into the ground and tilt follow the
// slot (a sized slot, such as rocks, stands each mesh's bounds bottom on the ground first). A layer whose slot is empty or only guessed is left out (its actor stays, without meshes, so Rebuild can
// place it once the slot is filled). The density map is imported too
// (/Game/Tir/Foliage/Density/T_Density_<landscape key>_<layer>, linear, no mips) for artists who build their own
// scatter. A push touches only its own landscape's actors (and those of a landscape no longer in the level); Rebuild
// places each landscape's layers in the current level from that landscape's points.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "Engine/DataAsset.h"
#include "TirFoliageImporter.generated.h"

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
	/** Degrees from east (+x) towards south (+y), 0 <= yaw < 360. */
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

/**
 * A Tír foliage layer's instances as the last push to one landscape sent them, and where they go in the level:
 * /Game/Tir/Foliage/Points/TirPoints_<landscape key>_<layer>. Rebuild foliage places them again from this asset alone.
 */
UCLASS()
class TIRBRIDGE_API UTirFoliagePoints : public UDataAsset
{
	GENERATED_BODY()

public:
	/** The layer's name in Tír. */
	UPROPERTY(VisibleAnywhere, BlueprintReadOnly, Category = "Foliage")
	FString LayerName;

	/** The layer's kind (conifer, broadleaf, shrubs, grass, flowers, rocks, custom). */
	UPROPERTY(VisibleAnywhere, BlueprintReadOnly, Category = "Foliage")
	FString Kind;

	/** The landscape the push went to (actor name). */
	UPROPERTY(VisibleAnywhere, BlueprintReadOnly, Category = "Foliage")
	FString Landscape;

	/** That landscape's key (LandscapeKey: label and a short hash of its actor path); empty in points of older pushes. */
	UPROPERTY(VisibleAnywhere, BlueprintReadOnly, AssetRegistrySearchable, Category = "Foliage")
	FString LandscapeKey;

	UPROPERTY(VisibleAnywhere, BlueprintReadOnly, Category = "Foliage")
	int32 Count = 0;

	/** Five floats per instance, as instances.bin has them: x, y, z (metres), yaw (degrees), scale. Not shown. */
	UPROPERTY()
	TArray<float> Records;

	/** Where Tír's frame lands in Unreal: the landscape's corner (cm), extent origin and size (m), height_res. */
	UPROPERTY()
	FVector2D CornerCm = FVector2D::ZeroVector;
	UPROPERTY()
	FVector2D OriginM = FVector2D::ZeroVector;
	UPROPERTY()
	FVector2D SizeM = FVector2D::ZeroVector;
	UPROPERTY()
	FVector2D HeightRes = FVector2D::ZeroVector;
	/** The push's Size in Unreal (ue.scale). */
	UPROPERTY()
	double UeScale = 1.0;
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
	/** Layers left out because their slot in the set-up is empty or only guessed. */
	TArray<FString> EmptyLayers;
	/** Every layer's kind, by layer name. */
	TMap<FString, FString> Kinds;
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

class TIRBRIDGE_API FTirInstancedFoliageImporter : public ITirFoliageImporter
{
public:
	/** foliage.json's format_version this importer reads. */
	static constexpr int32 FormatVersion = 1;

	virtual FTirFoliageResult Import(const FTirFoliageRequest& Request, TirBridge::FRunLog& Log) override;

	/**
	 * Place every Tír foliage layer in the level again from its landscape's points asset and the current slots in the
	 * set-up (after an artist changed them). Only layers of landscapes in this level; an actor of an older push (no
	 * landscape key) is left as it is, with a warning. Layers whose slot is empty or guessed lose their meshes and are
	 * listed in the result's EmptyLayers.
	 */
	static FTirFoliageResult RebuildAll(TirBridge::FRunLog& Log);

	/** Read instances.bin; false with OutError for a damaged file. */
	static bool ReadInstances(const FString& Path, TArray<FTirFoliageInstance>& Out, FString& OutError);
};
