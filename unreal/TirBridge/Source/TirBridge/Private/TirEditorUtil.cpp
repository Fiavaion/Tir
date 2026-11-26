// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirEditorUtil.h"

#include "AssetCompilingManager.h"
#include "AssetImportTask.h"
#include "AssetToolsModule.h"
#include "Containers/StringConv.h"
#include "EditorAssetLibrary.h"
#include "Editor.h"
#include "Engine/Texture2D.h"
#include "IAssetTools.h"
#include "Landscape.h"
#include "Misc/SecureHash.h"

namespace TirBridge
{
	UWorld* EditorWorld()
	{
		return GEditor ? GEditor->GetEditorWorldContext().World() : nullptr;
	}

	void FinishCompiling()
	{
		FAssetCompilingManager::Get().FinishAllCompilation();
	}

	void SaveTirAsset(UObject* Asset, bool bSave, FRunLog& Log)
	{
		if (!bSave || !Asset)
		{
			return;
		}
		if (!Asset->GetPathName().StartsWith(TEXT("/Game/Tir/")) || !UEditorAssetLibrary::SaveLoadedAsset(Asset, false))
		{
			Log.Add(FString::Printf(TEXT("STEP FAILED: save %s"), *Asset->GetPathName()));
		}
	}

	FVector2D TerrainCorner(const ALandscape* Land)
	{
		FVector Origin, Extent;
		Land->GetActorBounds(false, Origin, Extent);
		return FVector2D(Origin.X - Extent.X, Origin.Y - Extent.Y);
	}

	FString PyList(const TArray<FString>& Items)
	{
		TArray<FString> Quoted;
		for (const FString& Item : Items)
		{
			Quoted.Add(TEXT("'") + Item + TEXT("'"));
		}
		return TEXT("[") + FString::Join(Quoted, TEXT(", ")) + TEXT("]");
	}

	FString JsonNumber(double Value)
	{
		return PyRepr(Value);
	}

	FString JsonNumbers(const TArray<double>& Values)
	{
		TArray<FString> Parts;
		for (double V : Values)
		{
			Parts.Add(PyRepr(V));
		}
		return TEXT("[") + FString::Join(Parts, TEXT(", ")) + TEXT("]");
	}

	FString Sha1Hex(const FString& Text, int32 Digits)
	{
		const FTCHARToUTF8 Utf8(*Text);
		uint8 Hash[FSHA1::DigestSize];
		FSHA1::HashBuffer(Utf8.Get(), Utf8.Length(), Hash);
		FString Hex = BytesToHex(Hash, FSHA1::DigestSize).ToLower();
		return Hex.Left(Digits);
	}

	FString LandscapeLabel(const ALandscape* Land)
	{
		FString Label = Land->GetActorLabel();
		if (Label.IsEmpty())
		{
			Label = Land->GetName();
		}
		FString Out;
		for (int32 I = 0; I < Label.Len(); ++I)
		{
			const TCHAR C = Label[I];
			// One "_" per code point, as Python iterates a str: a surrogate pair is one character.
			if (StringConv::IsHighSurrogate(C) && I + 1 < Label.Len() && StringConv::IsLowSurrogate(Label[I + 1]))
			{
				++I;
			}
			const bool bAsciiAlnum = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			Out.AppendChar(bAsciiAlnum ? C : TEXT('_'));
		}
		Out.TrimCharInline(TEXT('_'), nullptr);
		Out.LeftInline(40);
		return Out.IsEmpty() ? FString(TEXT("Landscape")) : Out;
	}

	FString LandscapeKey(const ALandscape* Land)
	{
		return FString::Printf(TEXT("%s_%s"), *LandscapeLabel(Land), *Sha1Hex(Land->GetPathName(), 6));
	}

	UTexture2D* ImportTexture(const FString& File, const FString& Dir, const FString& Name, bool bReplace, FString& OutError)
	{
		UAssetImportTask* Task = NewObject<UAssetImportTask>();
		Task->Filename = File;
		Task->DestinationPath = Dir;
		Task->DestinationName = Name;
		Task->bReplaceExisting = bReplace;
		Task->bAutomated = true;
		Task->bSave = false;
		FAssetToolsModule::GetModule().Get().ImportAssetTasks({Task});
		UTexture2D* Tex = nullptr;
		if (!Task->ImportedObjectPaths.IsEmpty())
		{
			Tex = Cast<UTexture2D>(UEditorAssetLibrary::LoadAsset(Task->ImportedObjectPaths[0]));
		}
		if (!Tex)
		{
			OutError = FString::Printf(TEXT("importing %s gave no texture"), *FPaths::GetCleanFilename(File));
		}
		return Tex;
	}
}
