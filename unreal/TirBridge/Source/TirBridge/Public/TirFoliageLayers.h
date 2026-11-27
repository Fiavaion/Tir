// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Engine/DataAsset.h"
#include "TirSetup.h"
#include "TirFoliageLayers.generated.h"

USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirFoliageMeshList
{
	GENERATED_BODY()

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TArray<FTirFoliageMesh> Meshes;
};

/**
 * Where the meshes Tír's foliage is drawn with were chosen before /Game/Tir/TirSetup (UTirSetup copies the entries
 * that are not placeholders in on first use): /Game/Tir/Foliage/TirFoliageLayers.
 * Kinds maps a layer kind (conifer, broadleaf, shrubs, grass, flowers, rocks, custom) to its meshes; Layers maps a
 * Tír layer name to meshes and wins over its kind. The plugin no longer writes or reads it for placement; it stays
 * loadable for that copy.
 */
UCLASS(BlueprintType)
class TIRBRIDGE_API UTirFoliageLayers : public UDataAsset
{
	GENERATED_BODY()

public:
	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TMap<FString, FTirFoliageMeshList> Kinds;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TMap<FString, FTirFoliageMeshList> Layers;
};
