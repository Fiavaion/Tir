// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Kismet/BlueprintFunctionLibrary.h"
#include "TirBridgeLibrary.generated.h"

/**
 * The plugin's bridge steps for Blueprint and Python (unreal.TirBridgeLibrary), so a headless test or an editor
 * script can run exactly what the watcher runs on each tick. Results are the JSON written to ack.json / pull-ack.json.
 */
UCLASS()
class TIRBRIDGE_API UTirBridgeLibrary : public UBlueprintFunctionLibrary
{
	GENERATED_BODY()

public:
	/** Import the push in a layer folder (as the watcher does); the ack as JSON, or "" when there was nothing new. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString ProcessPush(const FString& LayerFolder, bool bForce);

	/** Answer the pull request in a layer folder; the pull ack as JSON, or "" when there was nothing new. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString ProcessPull(const FString& LayerFolder, bool bForce);

	/** The bridge root the plugin watches. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString GetBridgeRoot();

	/**
	 * Tír's foliage in the level, for checks: {"generating": bool, "layers": {"<volume label>": {"instances": n,
	 * "components": n, "generating": bool}}}, counting instanced static mesh instances on each TirFoliage volume.
	 */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static FString FoliageStatus();

	/** Apply the meshes in /Game/Tir/Foliage/TirFoliageLayers to Tír's foliage and generate it again; layers rebuilt. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static int32 RebuildFoliage();

	/** True while the plugin polls the bridge folder itself. */
	UFUNCTION(BlueprintCallable, Category = "Tir Bridge")
	static bool IsWatching();
};
