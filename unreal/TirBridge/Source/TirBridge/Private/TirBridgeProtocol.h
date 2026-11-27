// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// The file bridge's wire format, as docs/ue/bridge-protocol.md defines it and crates/tir-ue/src/bridge.rs and
// tir_bridge.py read and write it. Nothing here touches the editor.
#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "Dom/JsonValue.h"

DECLARE_LOG_CATEGORY_EXTERN(LogTirBridge, Log, All);

namespace TirBridge
{
	/** Manifest and ack version this plugin reads (tir_ue::PROTOCOL_VERSION). */
	constexpr int32 ProtocolVersion = 2;
	/** Largest vertices-per-side a pull may ask for: the biggest valid landscape size. */
	constexpr int32 MaxExportRes = 8161;
	/** The file the plugin keeps at the bridge root while it watches, so tir_bridge.py does not import twice. */
	inline const TCHAR* PluginFlagFile = TEXT("tir-plugin.json");
	/** A flag older than this is a stale one (the editor that wrote it is gone). */
	constexpr int64 PluginFlagFreshSeconds = 15;

	/** Where the bridge folder comes from, for the panel. */
	enum class EBridgeRootSource : uint8
	{
		TirBridgeDir,
		TirHome,
		ProjectSetting,
		Documents,
	};

	/**
	 * The bridge root, resolved as Tír resolves it (bridge.rs, tir_core::folders::tir_dir): TIR_BRIDGE_DIR, else
	 * TIR_HOME/Bridge, else the project setting, else Documents/Tir/Bridge (Windows: the Documents known folder,
	 * which follows OneDrive).
	 */
	FString ResolveBridgeRoot(EBridgeRootSource* OutSource = nullptr);
	FText DescribeRootSource(EBridgeRootSource Source);

	/** `Rel` (a manifest path, `/` separated) resolved under `Folder`; false with `OutError` when it escapes it. */
	bool ResolveInside(const FString& Folder, const FString& Rel, FString& OutPath, FString& OutError);

	/** Plain names only: they go into asset paths (tir_import.layer_name_ok). */
	bool LayerNameOk(const FString& Name);

	/** Python's repr() of a float: the shortest text that reads back the same, with ".0" on whole numbers. */
	FString PyRepr(double Value);

	/** Python's "%g". */
	FString PyG(double Value);

	int64 UnixNow();

	/**
	 * The JSON object in `Path`. Missing file: null with bMissing. Unreadable or not an object: null with OutError
	 * set to "<file name>: <reason>". With bNumbersAsText each number keeps its text (1 and 1.0 stay apart).
	 */
	TSharedPtr<FJsonObject> ReadJsonObject(const FString& Path, bool& bMissing, FString& OutError, bool bNumbersAsText = false);

	/** Write `Object` (pretty, one-space indent like tir_bridge.py) to `Path` through `<Path>.tmp` and a rename. */
	bool WriteJsonAtomic(const FString& Path, const TSharedRef<FJsonObject>& Object);

	/** Two seq values are the same push (numbers by value, text by text, null and missing alike). */
	bool SameSeq(const TSharedPtr<FJsonValue>& A, const TSharedPtr<FJsonValue>& B);

	FString SeqText(const TSharedPtr<FJsonValue>& Seq);

	TArray<TSharedPtr<FJsonValue>> StringArray(const TArray<FString>& Items);

	/** The ack tir_bridge.py writes (ack.json), field for field. */
	struct FAck
	{
		TSharedPtr<FJsonValue> Seq;
		bool bOk = false;
		FString Message;
		TArray<FString> Warnings;
		TArray<FString> Layers;
		TArray<FString> PaintLayers;
		TArray<FString> Splines;
		TArray<FString> Foliage;
		/** Foliage layers left out for want of chosen meshes ("foliage_empty"). */
		TArray<FString> FoliageEmpty;
		bool bWriteSplines = true;
		FString Landscape;

		TSharedRef<FJsonObject> ToJson() const;
	};

	/** A run's log lines, written to <layer folder>/tir_import.log like tir_import.flush. */
	struct FRunLog
	{
		TArray<FString> Lines;
		void Add(const FString& Line);
		void Flush(const FString& Path) const;
	};
}
