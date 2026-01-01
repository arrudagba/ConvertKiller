import { useRef, useState, DragEvent } from "react";
import { IoCloudUploadOutline } from "react-icons/io5";

type DropZoneProps = {
  onFilesAdded: (files: FileList) => void;
};

export function DropZone({ onFilesAdded }: DropZoneProps) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [isDragging, setIsDragging] = useState(false);

  const handleDrop = (e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDragging(false);

    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      onFilesAdded(e.dataTransfer.files);
      e.dataTransfer.clearData();
    }
  };

  const handleFileSelect = (e: React.ChangeEvent<HTMLInputElement>) => {
    if (e.target.files && e.target.files.length > 0) {
      onFilesAdded(e.target.files);
      e.target.value = "";
    }
  };

  return (
    <div
      onDragOver={(e) => {
        e.preventDefault();
        setIsDragging(true);
      }}
      onDragLeave={() => setIsDragging(false)}
      onDrop={handleDrop}
      className={`border-2 border-dashed rounded-2xl p-24 flex flex-col items-center justify-center transition-colors
        ${isDragging ? "border-gray-400 bg-[#23232b]" : "border-gray-600"}
      `}
    >
      <IoCloudUploadOutline className="text-gray-400 text-8xl mb-6" />

      <p className="text-gray-400 text-base mb-6">Drop or Choose File</p>

      <button
        onClick={() => inputRef.current?.click()}
        className="bg-gray-600 hover:bg-gray-500 text-white px-6 py-2 rounded-md text-sm transition-colors"
      >
        Browse Files
      </button>

      <input
        ref={inputRef}
        type="file"
        multiple
        className="hidden"
        onChange={handleFileSelect}
      />
    </div>
  );
}
