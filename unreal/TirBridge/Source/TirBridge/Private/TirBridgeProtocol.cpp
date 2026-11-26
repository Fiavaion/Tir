// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeProtocol.h"

#include "HAL/FileManager.h"
#include "HAL/PlatformMisc.h"
#include "HAL/PlatformProcess.h"
#include "Misc/DateTime.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "Policies/PrettyJsonPrintPolicy.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "TirBridgeSettings.h"

#include <cstdio>
DEFINE_LOG_CATEGORY(LogTirBridge);

#define LOCTEXT_NAMESPACE "TirBridge"

namespace TirBridge
{
	static FString EnvVar(const TCHAR* Name)
	{
		return FPlatformMisc::GetEnvironmentVariable(Name).TrimStartAndEnd();
	}

	FString ResolveBridgeRoot(EBridgeRootSource* OutSource)
	{
		auto Done = [OutSource](EBridgeRootSource Source, FString Path)
		{
			if (OutSource)
			{
				*OutSource = Source;
			}
			FPaths::NormalizeDirectoryName(Path);
			return FPaths::ConvertRelativePathToFull(Path);
		};
		const FString BridgeDir = EnvVar(TEXT("TIR_BRIDGE_DIR"));
		if (!BridgeDir.IsEmpty())
		{
			return Done(EBridgeRootSource::TirBridgeDir, BridgeDir);
		}
		const FString TirHome = EnvVar(TEXT("TIR_HOME"));
		if (!TirHome.IsEmpty())
		{
			return Done(EBridgeRootSource::TirHome, FPaths::Combine(TirHome, TEXT("Bridge")));
		}
		const UTirBridgeSettings* Settings = GetDefault<UTirBridgeSettings>();
		if (Settings && !Settings->BridgeFolder.Path.TrimStartAndEnd().IsEmpty())
		{
			return Done(EBridgeRootSource::ProjectSetting, Settings->BridgeFolder.Path.TrimStartAndEnd());
		}
		// FPlatformProcess::UserDir() is the Documents folder (on Windows the known folder, which follows OneDrive).
		return Done(EBridgeRootSource::Documents, FPaths::Combine(FPlatformProcess::UserDir(), TEXT("Tir"), TEXT("Bridge")));
	}

	FText DescribeRootSource(EBridgeRootSource Source)
	{
		switch (Source)
		{
		case EBridgeRootSource::TirBridgeDir:
			return LOCTEXT("SourceBridgeDir", "set by TIR_BRIDGE_DIR");
		case EBridgeRootSource::TirHome:
			return LOCTEXT("SourceTirHome", "set by TIR_HOME");
		case EBridgeRootSource::ProjectSetting:
			return LOCTEXT("SourceSetting", "set in Editor Preferences > Plugins > Tir Bridge");
		default:
			return LOCTEXT("SourceDefault", "the default, Documents/Tir/Bridge");
		}
	}

	bool ResolveInside(const FString& Folder, const FString& Rel, FString& OutPath, FString& OutError)
	{
		OutError = FString::Printf(TEXT("refusing a file outside the push folder: '%s'"), *Rel);
		if (Rel.IsEmpty() || !FPaths::IsRelative(Rel) || Rel.StartsWith(TEXT("/")) || Rel.StartsWith(TEXT("\\")))
		{
			return false;
		}
		FString Base = FPaths::ConvertRelativePathToFull(Folder);
		FPaths::NormalizeDirectoryName(Base);
		FString Path = FPaths::Combine(Base, Rel);
		FPaths::NormalizeFilename(Path);
		if (!FPaths::CollapseRelativeDirectories(Path))
		{
			return false;
		}
		Path = FPaths::ConvertRelativePathToFull(Path);
		if (Path.Equals(Base, ESearchCase::IgnoreCase) || !FPaths::IsUnderDirectory(Path, Base))
		{
			return false;
		}
		OutPath = Path;
		OutError.Reset();
		return true;
	}

	bool LayerNameOk(const FString& Name)
	{
		if (Name.IsEmpty() || Name.Len() > 64)
		{
			return false;
		}
		bool bAlnum = false;
		for (TCHAR C : Name)
		{
			const bool bAsciiAlnum = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			if (!bAsciiAlnum && C != '_')
			{
				return false;
			}
			bAlnum |= bAsciiAlnum;
		}
		// Python's "".isalnum() is False: a name of only underscores is refused.
		return bAlnum;
	}

	FString PyRepr(double Value)
	{
		if (FMath::IsNaN(Value))
		{
			return TEXT("nan");
		}
		if (!FMath::IsFinite(Value))
		{
			return Value > 0 ? TEXT("inf") : TEXT("-inf");
		}
		FString Text;
		for (int32 Precision = 1; Precision <= 17; ++Precision)
		{
			ANSICHAR Buffer[64];
			std::snprintf(Buffer, sizeof(Buffer), "%.*g", Precision, Value);
			Text = ANSI_TO_TCHAR(Buffer);
			if (FCString::Atod(*Text) == Value)
			{
				break;
			}
		}
		// Python writes exponents from 1e16 up and below 1e-4; "%g" switches at the precision instead.
		if (!Text.Contains(TEXT("e")) && !Text.Contains(TEXT(".")) && !Text.Contains(TEXT("inf")))
		{
			Text += TEXT(".0");
		}
		return Text;
	}

	FString PyG(double Value)
	{
		return FString::Printf(TEXT("%g"), Value);
	}

	int64 UnixNow()
	{
		return FDateTime::UtcNow().ToUnixTimestamp();
	}

	TSharedPtr<FJsonObject> ReadJsonObject(const FString& Path, bool& bMissing, FString& OutError, bool bNumbersAsText)
	{
		bMissing = false;
		OutError.Reset();
		if (!IFileManager::Get().FileExists(*Path))
		{
			bMissing = true;
			return nullptr;
		}
		FString Text;
		const FString Name = FPaths::GetCleanFilename(Path);
		if (!FFileHelper::LoadFileToString(Text, *Path))
		{
			// Gone between the check and the read (Tír replaces files by rename): as good as missing.
			bMissing = !IFileManager::Get().FileExists(*Path);
			if (!bMissing)
			{
				OutError = FString::Printf(TEXT("%s: could not be read"), *Name);
			}
			return nullptr;
		}
		TSharedPtr<FJsonValue> Value;
		const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(Text);
		if (!FJsonSerializer::Deserialize(Reader, Value, bNumbersAsText ? FJsonSerializer::EFlags::StoreNumbersAsStrings : FJsonSerializer::EFlags::None) || !Value.IsValid())
		{
			OutError = FString::Printf(TEXT("%s: %s"), *Name, *Reader->GetErrorMessage());
			return nullptr;
		}
		if (Value->Type != EJson::Object)
		{
			OutError = FString::Printf(TEXT("%s: expected a JSON object"), *Name);
			return nullptr;
		}
		return Value->AsObject();
	}

	bool WriteJsonAtomic(const FString& Path, const TSharedRef<FJsonObject>& Object)
	{
		FString Text;
		const TSharedRef<TJsonWriter<TCHAR, TPrettyJsonPrintPolicy<TCHAR>>> Writer =
			TJsonWriterFactory<TCHAR, TPrettyJsonPrintPolicy<TCHAR>>::Create(&Text);
		if (!FJsonSerializer::Serialize(Object, Writer))
		{
			return false;
		}
		const FString Tmp = Path + TEXT(".tmp");
		if (!FFileHelper::SaveStringToFile(Text, *Tmp, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
		{
			UE_LOG(LogTirBridge, Warning, TEXT("could not write %s"), *Tmp);
			return false;
		}
		if (!IFileManager::Get().Move(*Path, *Tmp, /*Replace*/ true, /*EvenIfReadOnly*/ true))
		{
			UE_LOG(LogTirBridge, Warning, TEXT("could not replace %s"), *Path);
			return false;
		}
		return true;
	}

	bool SameSeq(const TSharedPtr<FJsonValue>& A, const TSharedPtr<FJsonValue>& B)
	{
		const bool bANull = !A.IsValid() || A->IsNull();
		const bool bBNull = !B.IsValid() || B->IsNull();
		if (bANull || bBNull)
		{
			return bANull == bBNull;
		}
		if (A->Type != B->Type)
		{
			return false;
		}
		switch (A->Type)
		{
		case EJson::Number:
			return A->AsNumber() == B->AsNumber();
		case EJson::String:
			return A->AsString() == B->AsString();
		case EJson::Boolean:
			return A->AsBool() == B->AsBool();
		default:
			return false;
		}
	}

	FString SeqText(const TSharedPtr<FJsonValue>& Seq)
	{
		if (!Seq.IsValid() || Seq->IsNull())
		{
			return TEXT("None");
		}
		if (Seq->Type == EJson::Number)
		{
			const double N = Seq->AsNumber();
			return N == FMath::RoundToDouble(N) ? FString::Printf(TEXT("%lld"), static_cast<long long>(N)) : PyRepr(N);
		}
		return Seq->AsString();
	}

	TArray<TSharedPtr<FJsonValue>> StringArray(const TArray<FString>& Items)
	{
		TArray<TSharedPtr<FJsonValue>> Out;
		for (const FString& Item : Items)
		{
			Out.Add(MakeShared<FJsonValueString>(Item));
		}
		return Out;
	}

	TSharedRef<FJsonObject> FAck::ToJson() const
	{
		TSharedRef<FJsonObject> O = MakeShared<FJsonObject>();
		O->SetField(TEXT("seq"), Seq.IsValid() ? Seq : MakeShared<FJsonValueNull>());
		O->SetBoolField(TEXT("ok"), bOk);
		O->SetStringField(TEXT("message"), Message);
		O->SetArrayField(TEXT("warnings"), StringArray(Warnings));
		O->SetArrayField(TEXT("layers"), StringArray(Layers));
		O->SetArrayField(TEXT("paint_layers"), StringArray(PaintLayers));
		if (bWriteSplines)
		{
			O->SetArrayField(TEXT("splines"), StringArray(Splines));
			O->SetArrayField(TEXT("foliage"), StringArray(Foliage));
			O->SetArrayField(TEXT("foliage_empty"), StringArray(FoliageEmpty));
		}
		if (!Landscape.IsEmpty())
		{
			O->SetStringField(TEXT("landscape"), Landscape);
		}
		O->SetNumberField(TEXT("time"), static_cast<double>(UnixNow()));
		return O;
	}

	void FRunLog::Add(const FString& Line)
	{
		const FString Full = TEXT("[tir] ") + Line;
		Lines.Add(Full);
		UE_LOG(LogTirBridge, Log, TEXT("%s"), *Full);
	}

	void FRunLog::Flush(const FString& Path) const
	{
		if (!FFileHelper::SaveStringToFile(FString::Join(Lines, TEXT("\n")) + TEXT("\n"), *Path,
				FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
		{
			UE_LOG(LogTirBridge, Warning, TEXT("could not write log %s"), *Path);
		}
	}
}

#undef LOCTEXT_NAMESPACE
