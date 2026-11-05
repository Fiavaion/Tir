// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#pragma once

#include "CoreMinimal.h"
#include "Engine/DeveloperSettings.h"
#include "TirBridgeSettings.generated.h"

/**
 * Editor > Plugins > Tír Bridge. Kept per user and per project (EditorPerProjectUserSettings), because the bridge
 * folder is a path on this computer.
 */
UCLASS(config = EditorPerProjectUserSettings, meta = (DisplayName = "Tír Bridge"))
class TIRBRIDGE_API UTirBridgeSettings : public UDeveloperSettings
{
	GENERATED_BODY()

public:
	UTirBridgeSettings();

	/**
	 * The bridge folder Tír writes pushes into (it holds one folder per edit layer, such as Tir). Empty: Tír's
	 * default, Documents/Tir/Bridge. The environment wins over this, as it does in Tír: TIR_BRIDGE_DIR, then
	 * TIR_HOME/Bridge.
	 */
	UPROPERTY(config, EditAnywhere, Category = "Bridge", meta = (DisplayName = "Bridge folder"))
	FDirectoryPath BridgeFolder;

	/**
	 * Leave the bridge folder to Tír's Python bridge (tir_bridge.py) instead of this plugin. The plugin then stops
	 * watching and tells the Python bridge it may poll again (see docs/ue/plugin.md).
	 */
	UPROPERTY(config, EditAnywhere, Category = "Bridge", meta = (DisplayName = "Use Python bridge instead"))
	bool bUsePythonBridge = false;

	/** Save the assets each push makes under /Game/Tir, so the level never points at unsaved assets. */
	UPROPERTY(config, EditAnywhere, Category = "Bridge", meta = (DisplayName = "Save Tír assets"))
	bool bSaveAssets = true;

	/** How often the bridge folder is checked for a new push or pull, in seconds. */
	UPROPERTY(config, EditAnywhere, Category = "Bridge", meta = (DisplayName = "Check every (s)", ClampMin = "0.1", ClampMax = "10"))
	float PollSeconds = 0.5f;

	virtual FName GetCategoryName() const override { return TEXT("Plugins"); }
};
