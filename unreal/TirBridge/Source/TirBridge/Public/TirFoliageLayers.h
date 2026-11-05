// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Engine/DataAsset.h"
#include "TirFoliageLayers.generated.h"

class UStaticMesh;

/** One mesh a foliage layer may place, and how often relative to the layer's other meshes. */
USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirFoliageMesh
{
	GENERATED_BODY()

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TSoftObjectPtr<UStaticMesh> Mesh;

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage", meta = (ClampMin = "1"))
	int32 Weight = 1;
};

USTRUCT(BlueprintType)
struct TIRBRIDGE_API FTirFoliageMeshList
{
	GENERATED_BODY()

	UPROPERTY(EditAnywhere, BlueprintReadWrite, Category = "Foliage")
	TArray<FTirFoliageMesh> Meshes;
};

/**
 * The one place to choose the meshes Tír's foliage is drawn with: /Game/Tir/Foliage/TirFoliageLayers.
 * Kinds maps a layer kind (conifer, broadleaf, shrubs, grass, flowers, rocks, custom) to its meshes; Layers maps a
 * Tír layer name to meshes and wins over its kind. The plugin fills in placeholder meshes for kinds it has not seen
 * and never changes an entry once it exists. After editing, push again from Tír (or press Rebuild foliage in the Tír
 * tab) to regenerate.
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
